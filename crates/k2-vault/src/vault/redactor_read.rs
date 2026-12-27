//! What the redactor looks for, read from the vault, and whether that was all.

use super::*;

impl LocalVault {
    /// Does [`redactor`](Self::redactor) know every value? `Err`: the first
    /// one it couldn't read, and so doesn't replace. Reads them all again.
    pub fn redactor_complete(&self) -> Result<()> {
        self.redact_values().1
    }

    /// What the redactor looks for, and the first value it couldn't read. A
    /// destroyed value is no gap.
    pub(super) fn redact_values(&self) -> (Vec<(String, SecretBytes)>, Result<()>) {
        let keys = self.keys.read();
        let conn = self.conn.lock();
        let mut vals: Vec<(String, SecretBytes)> = vec![];
        let mut gap = Ok(());
        let mut missed = |e: VaultError| {
            if gap.is_ok() {
                gap = Err(e);
            }
        };
        match conn.prepare("SELECT * FROM secret WHERE namespace = 'user' AND status != 'destroyed'") {
            Err(e) => missed(e.into()),
            Ok(mut st) => match st.query_map([], |r| Ok(read_secret_raw(r))) {
                Err(e) => missed(e.into()),
                Ok(it) => {
                    for r in it {
                        let (row, mac) = match r.map_err(VaultError::from).and_then(|r| r) {
                            Ok(r) => r,
                            Err(e) => {
                                missed(e);
                                continue;
                            }
                        };
                        if !row_mac_ok(&keys.row, &row, &mac) {
                            missed(VaultError::tamper("a secret failed its integrity check"));
                            continue;
                        }
                        match self.decrypt_version(&conn, &keys, &row.meta, row.meta.latest_version) {
                            Ok(v) => {
                                vals.extend(self.oauth_redact_parts(&conn, &keys, &row.meta, &v));
                                if v.len() >= SURFACE_MIN_LEN {
                                    vals.push((row.meta.name.clone(), v));
                                }
                            }
                            Err(e) if e.code == "not_found" => {}
                            Err(e) => missed(e),
                        }
                    }
                }
            },
        }
        (vals, gap)
    }
}
