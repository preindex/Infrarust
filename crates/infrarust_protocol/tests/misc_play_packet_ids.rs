#![allow(clippy::unwrap_used)]

use infrarust_protocol::registry::build_default_registry;
use infrarust_protocol::version::ProtocolVersion;
use infrarust_protocol::{CDisconnect, CPluginMessage, CSetContainerContent, CTabCompleteResponse};

#[test]
fn shifted_26_4_clientbound_ids_match_the_vanilla_registry() {
    let registry = build_default_registry();
    for version in [ProtocolVersion::V26_4, ProtocolVersion::V26_4_1] {
        assert_eq!(registry.get_packet_id::<CDisconnect>(version), Some(0x21));
        assert_eq!(
            registry.get_packet_id::<CTabCompleteResponse>(version),
            Some(0x10)
        );
        assert_eq!(
            registry.get_packet_id::<CPluginMessage>(version),
            Some(0x19)
        );
        assert_eq!(
            registry.get_packet_id::<CSetContainerContent>(version),
            Some(0x13)
        );
    }
}
