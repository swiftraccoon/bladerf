//! Build RAT-specific global identities from broadcast PLMN aliases.

use super::{Identity, Rat};

/// Each broadcast PLMN supplies a separate globally routable alias. GSM CGI
/// additionally uses the location area code; LTE ECGI and NR NCGI do not.
pub(super) fn global_keys(identity: &Identity) -> impl Iterator<Item = String> + '_ {
    identity.plmns.iter().filter_map(|plmn| {
        if !identity.basis.is_global() {
            return None;
        }
        let cell = identity.cell_identity?;
        let rat = identity.rat.label();
        if identity.rat == Rat::Gsm {
            let lac = identity.tracking_area_code?;
            Some(format!("{rat}:plmn={plmn}:lac={lac}:cell={cell}"))
        } else {
            Some(format!("{rat}:plmn={plmn}:cell={cell}"))
        }
    })
}
