use std::sync::OnceLock;
use std::time::Duration;

use infrarust_protocol::VarInt;
use infrarust_protocol::packets::cookie::SLoginCookieResponse;
use infrarust_protocol::packets::login::{
    CLoginSuccess, CSetCompression, Property, SLoginAcknowledged, SLoginPluginResponse,
};
use infrarust_protocol::registry::PacketRegistry;
use infrarust_protocol::version::{ConnectionState, ProtocolVersion};

use crate::error::CoreError;
use crate::session::client_bridge::ClientBridge;
use crate::session::context::{SessionContext, SessionIo};

pub(crate) async fn complete_login(
    ctx: &SessionContext<'_>,
    io: &mut SessionIo,
) -> Result<(), CoreError> {
    complete_login_within(ctx, io, infrarust_config::defaults::read_timeout()).await
}

pub(crate) async fn complete_login_within(
    ctx: &SessionContext<'_>,
    io: &mut SessionIo,
    acknowledgement: Duration,
) -> Result<(), CoreError> {
    let version = ctx.version();
    let registry = ctx.registry();
    let client = &mut io.client;

    enable_compression(
        client,
        ctx.services.config.compression_threshold,
        version,
        registry,
    )
    .await?;

    // ApplyOptions already activated encryption during online authentication.
    let options = if version.no_less_than(ProtocolVersion::V26_4)
        && ctx.services.config.compression_threshold >= 0
    {
        0x02
    } else {
        0
    };

    let profile = ctx.profile();
    let properties: Vec<Property> = profile
        .properties
        .iter()
        .map(|p| Property {
            name: p.name.clone(),
            value: p.value.clone(),
            signature: p.signature.clone(),
        })
        .collect();
    send_login_success(
        client,
        profile.uuid,
        &profile.username,
        &properties,
        version,
        registry,
        options,
    )
    .await?;

    if version.no_less_than(ProtocolVersion::V1_20_2) {
        tokio::time::timeout(
            acknowledgement,
            consume_login_acknowledged(client, version, registry),
        )
        .await
        .map_err(|_| {
            CoreError::Timeout("the client did not acknowledge its login in time".to_string())
        })??;
    } else {
        client.set_state(ConnectionState::Play);
    }

    if version.no_less_than(ProtocolVersion::V26_4) {
        if ctx.services.config.compression_threshold >= 0 {
            client.set_compression(ctx.services.config.compression_threshold);
        }
    }

    if let Some(threshold) = io.client.compression_threshold() {
        io.client_codec.notify_compression_change(threshold);
    }
    let state = io.client.state();
    io.entered(state);
    Ok(())
}

async fn enable_compression(
    client: &mut ClientBridge,
    threshold: i32,
    version: ProtocolVersion,
    registry: &PacketRegistry,
) -> Result<(), CoreError> {
    if threshold < 0 || version.less_than(ProtocolVersion::V1_8) {
        return Ok(());
    }
    let packet = CSetCompression {
        threshold: VarInt(threshold),
    };
    client.send_packet(&packet, registry).await?;
    if version.less_than(ProtocolVersion::V26_4) {
        client.set_compression(threshold);
        tracing::debug!(threshold, "client compression activated");
    } else {
        tracing::debug!(threshold, "client compression threshold announced");
    }
    Ok(())
}

async fn send_login_success(
    client: &mut ClientBridge,
    uuid: uuid::Uuid,
    username: &str,
    properties: &[Property],
    version: ProtocolVersion,
    registry: &PacketRegistry,
    options: u8,
) -> Result<(), CoreError> {
    static SESSION_ID: OnceLock<uuid::Uuid> = OnceLock::new();

    let login_success = CLoginSuccess {
        uuid,
        username: username.to_string(),
        properties: properties.to_vec(),
        strict_error_handling: version.no_less_than(ProtocolVersion::V1_20_5)
            && version.no_greater_than(ProtocolVersion::V1_21),
        session_id: version
            .no_less_than(ProtocolVersion::V26_2)
            .then(|| *SESSION_ID.get_or_init(uuid::Uuid::new_v4)),
        options,
    };

    client.send_packet(&login_success, registry).await?;
    tracing::debug!("sent LoginSuccess to client");
    Ok(())
}

async fn consume_login_acknowledged(
    client: &mut ClientBridge,
    version: ProtocolVersion,
    registry: &PacketRegistry,
) -> Result<(), CoreError> {
    let late = [
        registry.get_packet_id::<SLoginPluginResponse>(version),
        registry.get_packet_id::<SLoginCookieResponse>(version),
    ];
    let frame = loop {
        let frame = client
            .read_frame()
            .await?
            .ok_or(CoreError::ConnectionClosed)?;
        if !late.contains(&Some(frame.id)) {
            break frame;
        }
        tracing::debug!(
            id = frame.id,
            "dropping a late login answer sent before the client's LoginAcknowledged"
        );
    };

    match registry.decode_as::<SLoginAcknowledged>(&frame, version)? {
        Some(_) => {
            client.set_state(ConnectionState::Config);
            tracing::debug!("client LoginAcknowledged -> Config");
            Ok(())
        }
        None => Err(CoreError::Protocol(
            infrarust_protocol::ProtocolError::invalid("expected LoginAcknowledged from client"),
        )),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::limbo::test_helpers::test_proxy_services;
    use crate::player::PlayerSession;
    use crate::session::context::test_helpers::{test_connector, test_context, test_io};
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn modern_login_success_only_activates_compression_after_encryption() {
        for version in [ProtocolVersion::V26_4, ProtocolVersion::V26_4_1] {
            let services = test_proxy_services();
            let connector = test_connector();
            let (player, _commands) = PlayerSession::new_test(true);
            let mut ctx = test_context(&services, &connector, player);
            ctx.handshake.protocol_version = version;

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (accepted, _) = listener.accept().await.unwrap();
            let mut client = ClientBridge::new(accepted, Default::default(), version);
            let mut peer = ClientBridge::new(stream, Default::default(), version);
            // Both ends have already activated encryption through ApplyOptions.
            let key = [1; 16];
            client.enable_encryption(&key).unwrap();
            peer.enable_encryption(&key).unwrap();
            let mut io = test_io(&ctx, client);
            let registry = ctx.registry();

            let client_side = async {
                let frame = peer.read_frame().await.unwrap().unwrap();
                let compression = registry
                    .decode_as::<CSetCompression>(&frame, version)
                    .unwrap()
                    .unwrap();
                let frame = peer.read_frame().await.unwrap().unwrap();
                let success = registry
                    .decode_as::<CLoginSuccess>(&frame, version)
                    .unwrap()
                    .unwrap();
                assert_eq!(success.options, 0x02, "protocol {}", version.0);
                peer.send_packet(&SLoginAcknowledged, registry)
                    .await
                    .unwrap();
                compression.threshold.0
            };
            let (result, threshold) = tokio::join!(
                complete_login_within(&ctx, &mut io, Duration::from_secs(2)),
                client_side,
            );
            result.unwrap();
            assert_eq!(io.client.compression_threshold(), Some(threshold));
            assert_eq!(io.client.state(), ConnectionState::Config);
        }
    }
}
