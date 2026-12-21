//! The grant signer: one signed grant per VM, for root to check
//! ([`k2_node::admin::vmgrant`]).
//!
//! Each grant has a fresh key (128 random bits), lives [`GRANT_SECS`], names
//! this host, and carries only the size, network and time limit its run was
//! admitted with. The private key stays in [`Signer`], whose `Debug` shows
//! the kid alone.

use k2_node::admin::vm::{VmNetwork, VmSize, MAX_SECS_MIN};
use k2_node::admin::vmgrant::{check_keys, valid_host, GrantKey, JobGrant};
use k2_node::admin::vmops::VmStartOp;
use k2_node::node::vmrun::start_from;
use k2_node_proto::crypto::{hex, random_bytes, SigningKey};

/// As long as this service waits for root's start, and a margin: root checks
/// the grant again after it hashed the image and waited for its VM lock, so a
/// shorter one could run out during a slow start. Root takes each grant once,
/// on this host only.
pub const GRANT_SECS: i64 = crate::service::VM_START_WAIT.as_secs() as i64 + 30;
const _: () = assert!(GRANT_SECS <= k2_node::admin::vmgrant::GRANT_LIFETIME_MAX_SECS);

pub struct Signer {
    key: SigningKey,
    kid: String,
    host: String,
    image: String,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer").field("kid", &self.kid).finish_non_exhaustive()
    }
}

/// An account as root sees it: the same id in root's charset.
pub fn vm_account(account: &str) -> String {
    account.replace('_', "-")
}

/// Root binds a VM to its account and to this key. Runs attach no cache, so
/// one per account is enough.
pub fn ws_key(account: &str) -> String {
    k2_node_proto::cache::ws_key("k5c-svc", account)
}

impl Signer {
    /// Refuses a kid, host or image root would refuse, at start rather than
    /// at the first run.
    pub fn new(key: SigningKey, kid: &str, host: &str, image: &str) -> Result<Self, String> {
        check_keys(&[GrantKey { kid: kid.into(), public_key: key.spki_pem() }]).map_err(|e| format!("grant_kid: {}", e.message))?;
        if !valid_host(host) {
            return Err("host_id: 1-128 of A-Z a-z 0-9 . _ : -".into());
        }
        let s = Signer { key, kid: kid.into(), host: host.into(), image: image.into() };
        s.grant("acct_0", VmSize::S, VmNetwork::None, 60, 0).map_err(|e| format!("image: {e}"))?;
        Ok(s)
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// Root's ask for one VM. Root's shortest limit is a minute; the guest
    /// still gets the run's own.
    pub fn grant(&self, account: &str, size: VmSize, network: VmNetwork, timeout_secs: u64, now: i64) -> Result<VmStartOp, String> {
        let mut grant = JobGrant {
            key: format!("{}-g1", hex(&random_bytes(16)?)),
            host: self.host.clone(),
            account: vm_account(account),
            ws_key: ws_key(account),
            caches: vec![],
            size,
            image: self.image.clone(),
            network,
            max_secs: timeout_secs.max(MAX_SECS_MIN),
            issued_at: now,
            expires_at: now + GRANT_SECS,
            kid: self.kid.clone(),
            sig: String::new(),
        };
        let start = start_from(&grant, false);
        start.check().map_err(|e| e.message)?;
        grant.sign(&self.key)?;
        Ok(VmStartOp { start, grant })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_node::admin::vm::valid_fresh_key;
    use k2_node::admin::vmgrant::{verify_grant, UsedGrants, GRANT_EXPIRED, GRANT_MISMATCH, GRANT_WRONG_HOST};

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn root_accepts_each_grant_once_for_what_was_admitted() {
        let key = SigningKey::generate().unwrap();
        let pinned = [GrantKey { kid: "k1".into(), public_key: key.spki_pem() }];
        let s = Signer::new(key, "k1", "host-a", "2026.12.17-1").unwrap();
        let a = s.grant("acct_0011223344556677", VmSize::M, VmNetwork::Public, 5, NOW).unwrap();
        let b = s.grant("acct_0011223344556677", VmSize::M, VmNetwork::Public, 5, NOW).unwrap();
        assert!(valid_fresh_key(&a.grant.key) && a.grant.key != b.grant.key, "a fresh key each time");
        assert_eq!((a.grant.max_secs, a.grant.account.as_str()), (60, "acct-0011223344556677"));
        let root = |o: &VmStartOp, host: &str, now: i64| verify_grant(&o.start, &o.grant, &pinned, host, now, &UsedGrants::default()).map(|_| ()).map_err(|e| e.code);
        root(&a, "host-a", NOW + 1).unwrap();
        root(&a, "host-a", NOW + crate::service::VM_START_WAIT.as_secs() as i64).unwrap();
        assert_eq!(root(&a, "host-a", NOW + GRANT_SECS).unwrap_err(), GRANT_EXPIRED);
        assert_eq!(root(&a, "other", NOW).unwrap_err(), GRANT_WRONG_HOST);
        let mut wider = a.clone();
        wider.start.size = VmSize::L;
        assert_eq!(root(&wider, "host-a", NOW).unwrap_err(), GRANT_MISMATCH);
    }

    #[test]
    fn the_private_key_is_not_in_debug_and_bad_settings_are_refused() {
        let key = SigningKey::generate().unwrap();
        let pem = key.to_pkcs8_pem().unwrap();
        let s = Signer::new(SigningKey::from_pkcs8_pem(&pem).unwrap(), "k1", "h", "2026.12.17-1").unwrap();
        let d = format!("{s:?}");
        assert!(d.contains("k1") && !pem.lines().any(|l| d.contains(l)), "{d}");
        for (kid, host, image) in [("K 1", "h", "2026.12.17-1"), ("k1", "", "2026.12.17-1"), ("k1", "h", "../x")] {
            assert!(Signer::new(SigningKey::from_pkcs8_pem(&pem).unwrap(), kid, host, image).is_err(), "{kid} {host} {image}");
        }
    }
}
