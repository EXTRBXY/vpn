//! Кадры NothingVpn.Service. Запросы состояния и управления VPN (ADR-0001).
#[cfg(windows)]
pub mod windows_pipe;
use serde::{Deserialize, Serialize};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

pub const CONTRACT_VERSION: i32 = 5;
pub const MAX_FRAME_BYTES: u32 = 24 * 1024 * 1024;
const BODY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Proxy,
    Tun,
    TunApps,
}

/// Дельта счётчика син-бокса за интервал его таймера (около секунды).
/// Включает прямые и проксированные потоки, обработанные ядром; это не расход подписки.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficSample {
    pub sent_bytes: u64,
    pub received_bytes: u64,
    pub observed_at_ms: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub contract_version: i32,
    pub is_running: bool,
    pub mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic: Option<Vec<TrafficSample>>,
}

impl EngineStatus {
    pub fn same_connection(&self, other: &Self) -> bool {
        self.contract_version == other.contract_version
            && self.is_running == other.is_running
            && self.mode == other.mode
            && self.profile_id == other.profile_id
    }
    pub fn stopped() -> Self {
        Self {
            contract_version: CONTRACT_VERSION,
            is_running: false,
            mode: Mode::Proxy,
            profile_id: None,
            traffic: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub contract_version: i32,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<EngineStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ServiceError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<ServiceLogLine>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceLogLine {
    pub timestamp_utc: String,
    pub level: String,
    pub source: String,
    pub message: String,
}

#[derive(Serialize, Deserialize)]
pub struct ServiceError {
    pub code: String,
    pub message: String,
}

impl Message {
    pub fn new(kind: &str, id: Option<i64>) -> Self {
        Self {
            contract_version: CONTRACT_VERSION,
            kind: kind.into(),
            id,
            status: None,
            error: None,
            log: None,
        }
    }

    pub fn encode(&self) -> io::Result<Vec<u8>> {
        encode_frame(self)
    }

    pub async fn write(&self, stream: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        stream.write_all(&self.encode()?).await?;
        stream.flush().await
    }
}
fn encode_frame(message: &impl Serialize) -> io::Result<Vec<u8>> {
    let mut frame = vec![0; 4];
    serde_json::to_writer(&mut frame, message).map_err(|_| invalid_frame())?;
    let size = frame.len() - 4;
    if size > MAX_FRAME_BYTES as usize {
        return Err(invalid_frame());
    }
    frame[..4].copy_from_slice(&(size as u32).to_le_bytes());
    Ok(frame)
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command<'a, T> {
    GetStatus,
    Connect { request: &'a T },
    Disconnect,
}

impl<T: Serialize> Command<'_, T> {
    pub fn encode(&self, id: i64) -> io::Result<Vec<u8>> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Envelope<'a, T> {
            contract_version: i32,
            id: i64,
            #[serde(flatten)]
            command: &'a T,
        }
        encode_frame(&Envelope {
            contract_version: CONTRACT_VERSION,
            id,
            command: self,
        })
    }
}

/// Общая граница кадра для клиента и службы. По ADR-0001 таймер запускается
/// после полного заголовка, чтобы сохранить простаивающую подписку.
pub async fn read_frame(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0; 4];
    if stream.read(&mut header[..1]).await? == 0 {
        return Ok(None);
    }
    timeout(BODY_TIMEOUT, stream.read_exact(&mut header[1..])).await??;
    let size = u32::from_le_bytes(header);
    if !(1..=MAX_FRAME_BYTES).contains(&size) {
        return Err(invalid_frame());
    }
    let mut body = vec![0; size as usize];
    timeout(BODY_TIMEOUT, stream.read_exact(&mut body)).await??;
    // Serde допускает для структуры позиционный массив. В канале разрешён только объект.
    if body.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return Err(invalid_frame());
    }
    Ok(Some(body))
}

impl Message {
    pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Self>> {
        let Some(body) = read_frame(stream).await? else {
            return Ok(None);
        };
        let message: Self = serde_json::from_slice(&body).map_err(|_| invalid_frame())?;
        if message.kind.trim().is_empty() {
            return Err(invalid_frame());
        }
        Ok(Some(message))
    }
}

fn invalid_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Некорректное сообщение службы")
}

#[derive(Debug, PartialEq, Eq)]
pub enum QueryError {
    Transport,
    InvalidRequest,
    InvalidResponse,
    Version,
    Rejected,
}

/// Один запрос на уже проверенном соединении. Общий дедлайн задаёт клиент.
pub async fn query_status(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    id: i64,
) -> Result<EngineStatus, QueryError> {
    exchange(stream, id, Command::<()>::GetStatus).await
}

pub async fn exchange<T: Serialize>(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    id: i64,
    command: Command<'_, T>,
) -> Result<EngineStatus, QueryError> {
    let frame = command.encode(id).map_err(|_| QueryError::InvalidRequest)?;
    stream
        .write_all(&frame)
        .await
        .map_err(|_| QueryError::Transport)?;
    stream.flush().await.map_err(|_| QueryError::Transport)?;
    loop {
        let response = Message::read(stream)
            .await
            .map_err(|_| QueryError::Transport)?
            .ok_or(QueryError::Transport)?;
        if response.contract_version != CONTRACT_VERSION {
            return Err(QueryError::Version);
        }
        // Служба рассылает изменения всем соединениям, в том числе до ответа на getStatus.
        if response.kind == "status" && response.id.is_none() {
            continue;
        }
        if response.id != Some(id) {
            return Err(QueryError::InvalidResponse);
        }
        match (response.kind.as_str(), response.status, response.error) {
            ("result", Some(status), None) => {
                if status.contract_version != CONTRACT_VERSION {
                    return Err(QueryError::Version);
                }
                return Ok(status);
            }
            ("error", None, Some(error)) if error.code == "version" => {
                return Err(QueryError::Version);
            }
            ("error", None, Some(_)) => return Err(QueryError::Rejected),
            _ => return Err(QueryError::InvalidResponse),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::runtime::Builder;

    #[test]
    fn shared_dotnet_fixtures() {
        let fixture = include_str!(
            "../../../tests/NothingVpn.Application.Tests/Golden/service-status-v5.json"
        );
        let messages: Vec<Message> = serde_json::from_str(fixture).unwrap();
        assert_eq!(messages.len(), 4);
        let expected = messages
            .iter()
            .map(|message| {
                assert_eq!(message.contract_version, CONTRACT_VERSION);
                serde_json::to_string(message).unwrap()
            })
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(
            format!("[{expected}]"),
            fixture.lines().map(str::trim).collect::<String>()
        );
        assert!(messages[1].status == Some(EngineStatus::stopped()));
        assert_eq!(messages[2].status.as_ref().unwrap().mode, Mode::Tun);
        assert_eq!(messages[3].status.as_ref().unwrap().mode, Mode::TunApps);
    }

    #[test]
    fn framing_matches_windows_service() {
        Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let frame = Message::new("getStatus", Some(7)).encode().unwrap();
                assert_eq!(
                    frame[4..],
                    *br#"{"contractVersion":5,"type":"getStatus","id":7}"#
                );
                assert_eq!(frame[..4], ((frame.len() - 4) as u32).to_le_bytes());
                for n in 1..frame.len() {
                    assert!(Message::read(&mut &frame[..n]).await.is_err());
                }
                let frames = [frame.clone(), frame].concat();
                let mut reader = frames.as_slice();
                for _ in 0..2 {
                    assert_eq!(
                        Message::read(&mut reader).await.unwrap().unwrap().id,
                        Some(7)
                    );
                }
                assert!(Message::read(&mut reader).await.unwrap().is_none());
            });
    }

    #[test]
    fn malformed_lengths_and_payloads_are_rejected() {
        Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                for size in [0, MAX_FRAME_BYTES + 1, u32::MAX] {
                    let result = Message::read(&mut &size.to_le_bytes()[..]).await;
                    assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
                }
                for body in [
                    "null",
                    "{}",
                    r#"[5,"getStatus",7,null,null]"#,
                    r#"{"contractVersion":5,"type":" "}"#,
                    r#"{"contractVersion":5,"type":"getStatus","id":"7"}"#,
                ] {
                    let frame = [&(body.len() as u32).to_le_bytes()[..], body.as_bytes()].concat();
                    assert!(Message::read(&mut frame.as_slice()).await.is_err());
                }
            });
    }
}

#[cfg(test)]
mod traffic_compatibility_tests {
    use super::*;
    #[test]
    fn legacy_status_missing_traffic_and_same_connection() {
        let old = r#"{"contractVersion":5,"isRunning":true,"mode":"tun","profileId":"profile"}"#;
        let old: EngineStatus = serde_json::from_str(old).unwrap();
        assert!(old.traffic.is_none());
        let serialized = serde_json::to_value(&old).unwrap();
        assert!(serialized.get("traffic").is_none());
        let mut current = old.clone();
        current.traffic = Some(vec![TrafficSample {
            sent_bytes: 0,
            received_bytes: 122,
            observed_at_ms: 1798467200000,
        }]);
        assert!(old.same_connection(&current));
        let body = serde_json::to_value(current).unwrap();
        assert_eq!(body["traffic"][0]["receivedBytes"], 122);
        assert_eq!(body["contractVersion"], 5);
        assert_eq!(body["profileId"], "profile");
    }
}
