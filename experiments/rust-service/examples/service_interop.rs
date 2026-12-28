//! Изолированный обмен с ServiceFrameCodec .NET через stdin/stdout. Только синтетические данные.
use nothing_vpn_protocol::{EngineStatus, Message};
use nothing_vpn_service::{Command, serve_one};
use std::io::{self, Read, Write};
use tokio::io::{AsyncWriteExt, duplex};

fn main() -> io::Result<()> {
    let mut frames = Vec::new();
    io::stdin().take(1024 * 1024).read_to_end(&mut frames)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?
        .block_on(async {
            let (mut client, mut server) = duplex(frames.len() + 1024);
            client.write_all(&frames).await?;
            client.shutdown().await?;
            for _ in 0..5 {
                serve_one(&mut server, |command| match command {
                    Command::Connect { request, .. } => {
                        assert_eq!(request.rule_sets.len(), 1);
                        assert_eq!(request.rule_sets[0].content, [0, 251, 255]);
                        assert_eq!(request.domain_exceptions[0].domain, "xn--e1afmkfd.xn--p1ai");
                        Ok(EngineStatus {
                            is_running: true,
                            mode: request.mode,
                            profile_id: Some(request.profile.id),
                            ..EngineStatus::stopped()
                        })
                    }
                    Command::Disconnect => Ok(EngineStatus::stopped()),
                    _ => panic!("Лишняя команда"),
                })
                .await?;
            }
            drop(server);
            while let Some(reply) = Message::read(&mut client).await? {
                io::stdout().write_all(&reply.encode()?)?;
            }
            Ok(())
        })
}
