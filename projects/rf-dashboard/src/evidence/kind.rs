//! Stable monitor filter keys derived from decoded protocol discriminants.
//! Every entry is bounded independently of observed addresses, text or tuning.

#[cfg(test)]
mod tests;
mod wire;

use std::collections::BTreeMap;
use std::sync::LazyLock;

/// A named type has the same key and label wherever it appears in the inspector.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct TransmissionKind(Repr);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Repr {
    Wifi(u8, u8),
    Ais(u8),
    Adsb(u8),
    Named(Named),
}

// Keep the fixed type, label and persisted key together. The same rows supply
// the selectable catalog and the metadata for records produced by a decoder.
macro_rules! named_kinds {
    ($($protocol:literal { $($id:ident: ($key:literal, $label:literal)),+ $(,)? }),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
        pub(crate) enum Named { $($($id,)+)+ }
        impl Named {
            const ALL: &[Self] = &[$($(Self::$id,)+)+];
            fn description(self) -> (&'static str, &'static str, &'static str) {
                match self { $($(Self::$id => ($protocol, $key, $label),)+)+ }
            }
        }
    };
}

named_kinds! {
    "Wi-Fi" { WifiUnknown: ("wifi-other", "Unclassified frame") },
    "Bluetooth LE" {
        AdvInd: ("ble-adv", "Connectable advertisement"),
        AdvDirect: ("ble-directed", "Directed advertisement"),
        AdvNonconn: ("ble-nonconn", "Non-connectable advertisement"),
        ScanRequest: ("ble-scan-req", "Scan request"),
        ScanResponse: ("ble-scan-rsp", "Scan response"),
        Connect: ("ble-connect", "Connection request"),
        AdvScan: ("ble-scannable", "Scannable advertisement"),
        AdvExtended: ("ble-extended", "Extended or auxiliary advertisement"),
        LinkEmpty: ("ble-link-empty", "Empty link-layer PDU"),
        LinkData: ("ble-link-data", "Link-layer data"),
        LinkControl: ("ble-link-control", "Link-layer control"),
        BleOther: ("ble-other", "Other PDU"),
    },
    "IEEE 802.15.4" {
        IeeeBeacon: ("ieee-beacon", "Beacon"),
        IeeeData: ("ieee-data", "Data"),
        IeeeAck: ("ieee-ack", "Acknowledgment"),
        IeeeCommand: ("ieee-command", "MAC command"),
        IeeeOther: ("ieee-other", "Other MAC frame"),
    },
    "LTE" {
        LteSync: ("lte-sync", "Cell synchronization"),
        LteMib: ("lte-mib", "Master information block (MIB)"),
        LteSi: ("lte-si", "Decoded system information"),
        LtePaging: ("lte-paging", "Paging"),
        LteRar: ("lte-rar", "Random access response"),
        LteMixed: ("lte-mixed", "Multiple decoded message types"),
    },
    "5G NR" {
        NrSync: ("nr-sync", "Cell synchronization"),
        NrMib: ("nr-mib", "Master information block (MIB)"),
        NrSi: ("nr-si", "Decoded system information"),
        NrPaging: ("nr-paging", "Paging"),
        NrRar: ("nr-rar", "Random access response"),
        NrMixed: ("nr-mixed", "Multiple decoded message types"),
    },
    "LoRa packets" {
        LoraPacket: ("lora-packet", "PHY payload"),
        Meshtastic: ("lora-meshtastic", "Meshtastic"),
        LorawanJoin: ("lora-join", "LoRaWAN join request"),
    },
    "APRS" {
        AprsPosition: ("aprs-position", "Position"),
        AprsMicE: ("aprs-mice", "Mic-E position"),
        AprsMessage: ("aprs-message", "Message"),
        AprsStatus: ("aprs-status", "Status"),
        AprsTelemetry: ("aprs-telemetry", "Telemetry"),
        AprsWeather: ("aprs-weather", "Weather"),
        AprsObject: ("aprs-object", "Object"),
        AprsItem: ("aprs-item", "Item"),
        AprsQuery: ("aprs-query", "Query"),
        AprsThirdParty: ("aprs-third-party", "Third-party traffic"),
        AprsOther: ("aprs-other", "Other information"),
    },
    "AIS" { AisOther: ("ais-other", "Other message") },
    "ADS-B" { AdsbOther: ("adsb-other", "Squitter without a decoded type code") },
    "TPMS" {
        PmvC210: ("tpms-c210", "PMV-C210 report"),
        Pmv107j: ("tpms-107j", "PMV-107J report"),
    },
    "OOK sensors" {
        AcuriteIris: ("ook-iris", "AcuRite Iris report"),
        AcuriteTower: ("ook-tower", "AcuRite Tower report"),
        AcuriteAtlas: ("ook-atlas", "AcuRite Atlas report"),
        LaCrosse: ("ook-lacrosse", "La Crosse TX141TH-Bv2 report"),
        OregonThgr: ("ook-thgr122n", "Oregon THGR122N report"),
        OregonWgr: ("ook-wgr800", "Oregon WGR800 report"),
        GoveeButton: ("ook-govee-button", "Govee button press"),
        GoveeBattery: ("ook-govee-battery", "Govee battery report"),
        GoveeLeak: ("ook-govee-leak", "Govee water leak"),
        GoveeHeartbeat: ("ook-govee-heartbeat", "Govee heartbeat"),
        GoveeOther: ("ook-govee-other", "Other Govee event"),
    },
}

impl From<Named> for TransmissionKind {
    fn from(named: Named) -> Self {
        Self(Repr::Named(named))
    }
}

impl TransmissionKind {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Named::ALL
            .iter()
            .copied()
            .map(Self::from)
            .chain((0..=3).flat_map(|ty| (0..=15).map(move |sub| Self(Repr::Wifi(ty, sub)))))
            .chain((1..=28).map(|ty| Self(Repr::Ais(ty))))
            .chain((0..=31).map(|tc| Self(Repr::Adsb(tc))))
    }

    pub(crate) fn parse(key: &str) -> Option<Self> {
        static CATALOG: LazyLock<BTreeMap<String, TransmissionKind>> = LazyLock::new(|| {
            TransmissionKind::all()
                .map(|kind| (kind.key(), kind))
                .collect()
        });
        CATALOG.get(key).copied()
    }

    pub(crate) fn key(self) -> String {
        match self.0 {
            Repr::Wifi(ty, sub) => format!("wifi-{ty}-{sub}"),
            Repr::Ais(ty) => format!("ais-{ty}"),
            Repr::Adsb(tc) => format!("adsb-{tc}"),
            Repr::Named(named) => named.description().1.into(),
        }
    }

    pub(crate) fn protocol(self) -> &'static str {
        match self.0 {
            Repr::Wifi(_, _) => "Wi-Fi",
            Repr::Ais(_) => "AIS",
            Repr::Adsb(_) => "ADS-B",
            Repr::Named(named) => named.description().0,
        }
    }

    pub(crate) fn label(self) -> String {
        match self.0 {
            Repr::Wifi(ty, sub) => wire::wifi_label(ty, sub),
            Repr::Ais(ty) => format!("AIS · {} (type {ty})", wire::ais_name(ty)),
            Repr::Adsb(tc) => format!("ADS-B · {} (TC {tc})", wire::adsb_name(tc)),
            Repr::Named(named) => {
                let (protocol, _, label) = named.description();
                format!("{protocol} · {label}")
            }
        }
    }
}
