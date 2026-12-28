//! Обработчик запроса состояния. Хост отвечает за ACL, открытие и закрытие канала.
use nothing_vpn_protocol::{CONTRACT_VERSION, EngineStatus, Message, ServiceError};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Обслуживает один запрос без запуска движков. Состояние запрашивается у ядра только после проверки команды.
pub async fn serve_status(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    get_status: impl FnOnce() -> EngineStatus,
) -> io::Result<()> {
    let Some(request) = Message::read(stream).await? else {
        return Ok(());
    };
    let reply = if request.contract_version != CONTRACT_VERSION {
        error(
            request.id,
            "version",
            "Версия протокола не совпадает. Обновите приложение.",
        )
    } else if request.kind != "getStatus" || request.error.is_some() || request.status.is_some() {
        error(request.id, "protocol", "Ожидается запрос состояния.")
    } else {
        let mut reply = Message::new("result", request.id);
        reply.status = Some(get_status());
        reply
    };
    timeout(WRITE_TIMEOUT, reply.write(stream)).await?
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
