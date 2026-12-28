//! Один запрос v5. Хост отвечает за ACL, открытие и закрытие канала.
#[cfg(test)]
mod command_tests;
pub mod config;
pub mod connect;
pub mod host;
pub mod runtime;
use connect::{ConnectRequest, Engine};
use nothing_vpn_protocol::{CONTRACT_VERSION, EngineStatus, Message, ServiceError, read_frame};
use serde::Deserialize;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub enum Command {
    GetStatus,
    Disconnect,
    Connect {
        request: Box<ConnectRequest>,
        engine: Engine,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    contract_version: i32,
    #[serde(rename = "type")]
    kind: String,
    id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    #[serde(rename = "contractVersion")]
    _version: i32,
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "id")]
    _id: i64,
    request: Option<Box<ConnectRequest>>,
}

#[derive(Clone, Copy)]
pub enum Rejection {
    Version,
    Protocol,
    Failed,
}

impl Rejection {
    fn reply(self, id: Option<i64>) -> Message {
        let (code, message) = match self {
            Self::Version => (
                "version",
                "Версия протокола не совпадает. Обновите приложение.",
            ),
            Self::Protocol => ("protocol", "Некорректная команда службы."),
            Self::Failed => (
                "failed",
                "Не удалось выполнить команду. Проверьте параметры подключения.",
            ),
        };
        error(id, code, message)
    }
}

fn decode(body: &[u8]) -> Result<Command, Rejection> {
    let message: Envelope = serde_json::from_slice(body).map_err(|_| Rejection::Protocol)?;
    match (message.kind.as_str(), message.request) {
        ("getStatus", None) => Ok(Command::GetStatus),
        ("disconnect", None) => Ok(Command::Disconnect),
        ("connect", Some(mut request)) => {
            if request.contract_version != CONTRACT_VERSION {
                return Err(Rejection::Version);
            }
            let engine = request.validate().ok_or(Rejection::Failed)?;
            Ok(Command::Connect { request, engine })
        }
        _ => Err(Rejection::Protocol),
    }
}

/// Сначала проверяем стабильный конверт. Даже если будущая версия поменяет тело connect,
/// клиент должен получить код version и свой id. Ошибки разбора не содержат полей профиля.
fn dispatch(
    body: &[u8],
    execute: impl FnOnce(Command) -> Result<EngineStatus, Rejection>,
) -> Message {
    let Ok(header) = serde_json::from_slice::<Header>(body) else {
        return Rejection::Protocol.reply(None);
    };
    if header.kind.trim().is_empty() {
        return Rejection::Protocol.reply(None);
    }
    if header.contract_version != CONTRACT_VERSION {
        return Rejection::Version.reply(header.id);
    }
    match decode(body).and_then(execute) {
        Ok(status) => {
            let mut reply = Message::new("result", header.id);
            reply.status = Some(status);
            reply
        }
        Err(e) => e.reply(header.id),
    }
}

pub async fn serve_one(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    execute: impl FnOnce(Command) -> Result<EngineStatus, Rejection>,
) -> io::Result<()> {
    let reply = match read_frame(stream).await {
        Ok(None) => return Ok(()),
        Ok(Some(body)) => dispatch(&body, execute),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::TimedOut
            ) =>
        {
            Rejection::Protocol.reply(None)
        }
        Err(e) => return Err(e),
    };
    timeout(WRITE_TIMEOUT, reply.write(stream)).await?
}

pub async fn serve_status(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    get_status: impl FnOnce() -> EngineStatus,
) -> io::Result<()> {
    serve_one(stream, |command| match command {
        Command::GetStatus => Ok(get_status()),
        _ => Err(Rejection::Protocol),
    })
    .await
}

fn error(id: Option<i64>, code: &str, message: &str) -> Message {
    let mut reply = Message::new("error", id);
    reply.error = Some(ServiceError {
        code: code.into(),
        message: message.into(),
    });
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use nothing_vpn_protocol::{Mode, QueryError, query_status};
    use tokio::io::duplex;
    use tokio::runtime::Builder;

    #[test]
    fn client_receives_session_even_when_event_arrives_first() {
        Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                for mode in [Mode::Proxy, Mode::Tun, Mode::TunApps] {
                    let (mut client, mut server) = duplex(64);
                    let current = EngineStatus {
                        is_running: true,
                        mode,
                        profile_id: Some("sample".into()),
                        ..EngineStatus::stopped()
                    };
                    let expected = current.clone();
                    let worker = tokio::spawn(async move {
                        let mut event = Message::new("status", None);
                        event.status = Some(EngineStatus::stopped());
                        event.write(&mut server).await.unwrap();
                        serve_status(&mut server, || current).await.unwrap();
                    });
                    assert!(query_status(&mut client, 7).await.unwrap() == expected);
                    worker.await.unwrap();
                }
            });
    }

    #[test]
    fn rejects_wrong_version_or_command_before_consulting_engine() {
        Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                for (cmd, version, code) in [
                    ("getStatus", 4, "version"),
                    ("connect", CONTRACT_VERSION, "protocol"),
                    ("disconnect", CONTRACT_VERSION, "protocol"),
                ] {
                    let (mut client, mut server) = duplex(1024);
                    let mut request = Message::new(cmd, Some(12));
                    request.contract_version = version;
                    request.write(&mut client).await.unwrap();
                    serve_status(&mut server, || panic!("Неожиданный вызов ядра"))
                        .await
                        .unwrap();
                    let response = Message::read(&mut client).await.unwrap().unwrap();
                    assert_eq!(response.id, Some(12));
                    assert_eq!(response.error.unwrap().code, code);
                }
            });
    }

    #[test]
    fn client_rejects_mismatched_response() {
        Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                for (id, version, expected) in [
                    (2, CONTRACT_VERSION, QueryError::InvalidResponse),
                    (1, 4, QueryError::Version),
                ] {
                    let (mut client, mut server) = duplex(1024);
                    let mut response = Message::new("result", Some(id));
                    response.status = Some(EngineStatus {
                        contract_version: version,
                        ..EngineStatus::stopped()
                    });
                    response.write(&mut server).await.unwrap();
                    assert_eq!(query_status(&mut client, 1).await.err(), Some(expected));
                }
            });
    }
}
