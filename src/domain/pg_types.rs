//! PostgreSQL type families by OID: colour dot for the grid and sidebar, and a
//! human label. Port of `src/lib/pgTypes.ts`.

const BOOL_OIDS: &[u32] = &[16];
const NUMERIC_OIDS: &[u32] = &[20, 21, 23, 26, 700, 701, 790, 1700];

pub fn is_bool(oid: u32) -> bool {
    BOOL_OIDS.contains(&oid)
}

pub fn is_numeric(oid: u32) -> bool {
    NUMERIC_OIDS.contains(&oid)
}
