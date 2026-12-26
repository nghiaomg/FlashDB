//! PostgreSQL type families by OID: colour dot for the grid and sidebar, and a
//! human label. Port of `src/lib/pgTypes.ts`.

use crate::i18n;

const BOOL_OIDS: &[u32] = &[16];
const NUMERIC_OIDS: &[u32] = &[20, 21, 23, 26, 700, 701, 790, 1700];
const JSON_OIDS: &[u32] = &[114, 3802];
const DATE_TIME_OIDS: &[u32] = &[1082, 1083, 1114, 1184, 1266, 600, 601, 702, 703, 1969];
const TEXT_OIDS: &[u32] = &[25, 1043];
const BYTEA_OID: u32 = 17;

pub fn is_bool(oid: u32) -> bool {
    BOOL_OIDS.contains(&oid)
}

pub fn is_numeric(oid: u32) -> bool {
    NUMERIC_OIDS.contains(&oid)
}

pub fn is_json(oid: u32) -> bool {
    JSON_OIDS.contains(&oid)
}

pub fn is_date_time(oid: u32) -> bool {
    DATE_TIME_OIDS.contains(&oid)
}

/// Colour dot for a type family, as `0xRRGGBB`; `None` draws no dot.
pub fn type_dot_color(oid: u32) -> Option<u32> {
    if is_bool(oid) {
        return Some(0x3b82f6);
    }
    if is_numeric(oid) {
        return Some(0x8b5cf6);
    }
    if TEXT_OIDS.contains(&oid) {
        return Some(0x64748b);
    }
    if is_json(oid) {
        return Some(0xf97316);
    }
    if oid == BYTEA_OID {
        return Some(0x14b8a6);
    }
    if is_date_time(oid) {
        return Some(0x22c55e);
    }
    None
}

pub fn type_label(oid: u32) -> String {
    if is_bool(oid) {
        i18n::t("format.typeLabels.boolean")
    } else if is_numeric(oid) {
        i18n::t("format.typeLabels.numeric")
    } else if is_json(oid) {
        i18n::t("format.typeLabels.json")
    } else if TEXT_OIDS.contains(&oid) {
        i18n::t("format.typeLabels.text")
    } else if oid == BYTEA_OID {
        i18n::t("format.typeLabels.bytea")
    } else if is_date_time(oid) {
        i18n::t("format.typeLabels.dateTime")
    } else {
        i18n::tv("format.typeLabels.unknown", &[("oid", oid.to_string())])
    }
}
