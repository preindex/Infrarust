use crate::codec::{McBufReadExt, McBufWriteExt, VarInt};
use std::collections::BTreeMap;

define_twin_packets! {
    states: {
        #[derive(PartialEq, Eq)]
        CTransfer: Play / Clientbound = ids![
            V1_20_5 => 0x73,
            V1_21_2 => 0x7A,
            V1_21_9 => 0x7F,
            V26_1   => 0x81,
            V26_3   => 0x84,
            V26_4   => 0x85,
        ],
        #[derive(PartialEq, Eq)]
        CConfigTransfer: Config / Clientbound = ids![
            V1_20_5 => 0x0B,
            V26_3   => 0x0C,
        ],
    },
    encode_only: true,
    fields: {
        pub host: String,
        pub port: i32,
        pub properties: BTreeMap<String, String>,
    },
    shared_impl: {},
    decode(r, version): {
        let host = r.read_string()?;
        let port = r.read_var_int()?.0;
        let mut properties = BTreeMap::new();
        if version.no_less_than(crate::version::ProtocolVersion::V26_4) {
            let count = r.read_count("transfer property count")?;
            if count > 1024 { return Err(crate::ProtocolError::invalid("transfer property count exceeds 1024")); }
            for _ in 0..count { properties.insert(r.read_string()?, r.read_string()?); }
        }
        Ok(Self { host, port, properties })
    },
    encode(self, w, version): {
        w.write_string(&self.host)?;
        w.write_var_int(&VarInt(self.port))?;
        if version.no_less_than(crate::version::ProtocolVersion::V26_4) {
            if self.properties.len() > 1024 { return Err(crate::ProtocolError::invalid("transfer property count exceeds 1024")); }
            w.write_var_int(&VarInt(self.properties.len() as i32))?;
            for (key, value) in &self.properties { w.write_string(key)?; w.write_string(value)?; }
        }
        Ok(())
    },
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::packets::Packet;
    use crate::version::ProtocolVersion;

    #[test]
    fn test_transfer_round_trip() {
        let pkt = CTransfer {
            host: "play.example.com".to_string(),
            port: 25565,
            properties: BTreeMap::new(),
        };
        let mut buf = Vec::new();
        pkt.encode(&mut buf, ProtocolVersion::V1_21).unwrap();
        let decoded = CTransfer::decode(&mut buf.as_slice(), ProtocolVersion::V1_21).unwrap();
        assert_eq!(decoded.host, "play.example.com");
        assert_eq!(decoded.port, 25565);
    }

    #[test]
    fn transfer_26_4_round_trips_query_properties_and_bounds_count() {
        let pkt = CTransfer {
            host: "play.example.com".into(),
            port: 25565,
            properties: BTreeMap::from([("token".into(), "abc".into())]),
        };
        let mut bytes = Vec::new();
        pkt.encode(&mut bytes, ProtocolVersion::V26_4).unwrap();
        assert_eq!(
            CTransfer::decode(&mut bytes.as_slice(), ProtocolVersion::V26_4)
                .unwrap()
                .properties,
            pkt.properties
        );

        let mut malformed = Vec::new();
        malformed.write_string("x").unwrap();
        malformed.write_var_int(&VarInt(1)).unwrap();
        malformed.write_var_int(&VarInt(1025)).unwrap();
        assert!(CTransfer::decode(&mut malformed.as_slice(), ProtocolVersion::V26_4).is_err());
    }

    #[test]
    fn test_config_transfer_round_trip() {
        let pkt = CConfigTransfer {
            host: "hub.example.com".to_string(),
            port: 25566,
            properties: BTreeMap::new(),
        };
        let mut buf = Vec::new();
        pkt.encode(&mut buf, ProtocolVersion::V1_21).unwrap();
        let decoded = CConfigTransfer::decode(&mut buf.as_slice(), ProtocolVersion::V1_21).unwrap();
        assert_eq!(decoded, pkt);
    }
}
