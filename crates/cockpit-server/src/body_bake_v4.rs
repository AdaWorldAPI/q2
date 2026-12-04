//! Boot-time hydration of the **v4** FMA body bake — `/helix2` only.
//!
//! # This file touches nothing that already works
//!
//! It is a standalone fork in the sense `BodyHelix2.tsx` is a fork of
//! `BodyHelix.tsx` (#64): the v4 work gets its own copy of everything so it can
//! never regress a working route. Concretely, and non-negotiably:
//!
//! - **`/helix` is untouched.** It reads `helix_latest` from the manifest and
//!   the copy baked into `dist/` at image build. Nothing here is on that path,
//!   so a bug here cannot show up there.
//! - **`/osm` is untouched.** An earlier version of this module made
//!   [`crate::osm_slab_hydrate`]'s helpers generic to share them. That put the
//!   working map's hydration on the same code as an experimental body bake — a
//!   defect in the shared half would have broken the map. The duplication below
//!   is deliberate and is the cheaper half of that trade.
//! - **Producers are not referenced here, at all.** This module fetches an
//!   already-published artifact and writes it to a read-only cache. It never
//!   runs a baker, never reads a baker's inputs, and never writes into a
//!   directory a baker writes to. Bake sources and bake outputs live on the
//!   producer side; this side only ever consumes a published artifact.
//! - **It invents no credential variable.** The object store is reached with
//!   the deployment's existing `AWS_*` contract — `AWS_ENDPOINT_URL`,
//!   `AWS_S3_BUCKET_NAME`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`,
//!   `AWS_DEFAULT_REGION` — the same five every other consumer of this bucket
//!   reads, or the deployment's second set of the same five with a `2` suffix,
//!   which is preferred when complete (see [`s3_env`]). An earlier version of this module demanded `BODY_BAKE_V4_`-prefixed
//!   COPIES of all of them, which meant four duplicate secrets per deploy to
//!   serve one artifact; that is a configuration burden, not an isolation win.
//!   Shared read-only CREDENTIALS cannot move anything. Shared PATHS can, which
//!   is why the cache directory below is still v4's own and why `RAILWAY_VOL`
//!   (which steers the map's cache) is deliberately not consulted. That is the
//!   real boundary: credentials shared, paths never.
//! - **There is no v3 slot.** Not an oversight: a v3 slot here would be a
//!   second way to serve the shipped body, adjacent to the v4 one, and the
//!   whole reason `/helix2` exists is that the two must be separable. v3 is
//!   served by the path that already serves it.
//!
//! # Topology
//!
//! ```text
//!   S3  (durable source of truth, published by the baker — a different system)
//!    │   $AWS_ENDPOINT_URL2/$AWS_S3_BUCKET_NAME2  (else the unsuffixed set)
//!    │     /q2/bakes/$BODY_BAKE_V4_TAG/{$BODY_BAKE_V4_ASSET, SHA256SUMS}
//!    ▼
//!   volume  ($BODY_BAKE_V4_DIR, /volume01/body-v4, else temp)
//!    │
//!    ▼
//!   GET /api/bake/v4  (streamed from the file, same-origin)
//! ```
//!
//! # No defaults, ever
//!
//! Neither v4 coordinate has a default. A default artifact name is a bake this
//! deploy did not choose, and the only artifact that exists to default TO is
//! the v3 one — which is how a first version of this module came to point the
//! v4 route at the v3 bake. Unconfigured means unconfigured: the route says so
//! and serves nothing.
//!
//! # Only a VERIFIED path is ever served
//!
//! The verified path is published to [`verified_path`] after the checksum
//! passes, and the handler reads only that. Serving on file-existence alone
//! would hand out the bytes of a cached copy whose checksum FAILED and whose
//! replacement download then also failed — a file that is present, stale, and
//! wrong. A cached copy that fails its checksum is deleted before the retry,
//! so a failed hydrate leaves nothing behind to serve.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use object_store::aws::AmazonS3Builder;
use object_store::{ObjectStore, ObjectStoreExt};
use sha2::{Digest, Sha256};

/// Log prefix. Distinct from the OSM slab's so a boot log never conflates them.
const LABEL: &str = "body bake v4";

/// The verified artifact, published once at boot. Absent = nothing to serve.
static VERIFIED: OnceLock<PathBuf> = OnceLock::new();

/// The bake as read back from its Lance datasets, published once at boot.
/// When present it is what the route serves; the file in [`VERIFIED`] is the
/// fallback for a deploy whose lowering failed.
static LOWERED: OnceLock<crate::body_v4_lance::Lowered> = OnceLock::new();

/// The published bytes, as read back from Lance, or `None` when this deploy
/// serves from the verified file (or not at all).
#[must_use]
pub fn lowered_wire() -> Option<axum::body::Bytes> {
    LOWERED.get().map(|l| l.wire.clone())
}

/// The checksum-verified artifact, or `None` when this deploy has none.
///
/// The ONLY accessor the request path may use. A path that exists on disk is
/// not evidence it verified.
#[must_use]
pub fn verified_path() -> Option<&'static Path> {
    VERIFIED.get().map(PathBuf::as_path)
}

/// `std::env::var`, with an empty value treated as absent — a platform
/// variable can exist as a row that was never filled in, and that must fail
/// exactly like an unset one rather than attempt a doomed call with an empty
/// bucket name.
fn env_var_nonempty(key: &str) -> Option<String> {
    // The surrounding-quote strip is defensive, not cosmetic: some variables in
    // these containers arrive wrapped in literal `"` (documented for the token
    // vars in `medcare-rs`'s CLAUDE.md), and an unstripped value fails auth in a
    // way that reads as a bad credential rather than a quoting artifact.
    // Trim, THEN unquote, THEN trim again. The second trim is not redundant:
    // a value written as `"  x  "` has its padding INSIDE the quotes, so a
    // single leading trim sees only the quote characters and leaves the spaces
    // behind once they are removed. Caught by
    // `every_object_store_value_is_unquoted_before_it_reaches_the_client`.
    std::env::var(key)
        .ok()
        .map(|v| {
            v.trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_string()
        })
        .filter(|v| !v.is_empty())
}

/// A name interpolated into BOTH an S3 key and a filesystem path.
///
/// Not decoration: `..`, `/`, or a backslash here would read a different
/// prefix and write outside the cache directory. Restricting the alphabet
/// makes both uses safe by construction rather than by careful escaping at
/// each site.
fn is_safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && !s.contains("..")
}

fn checked(key: &str) -> Option<String> {
    match env_var_nonempty(key) {
        None => None,
        Some(v) if is_safe_name(&v) => Some(v),
        Some(bad) => {
            tracing::warn!(
                rejected = %bad, key,
                "{LABEL}: name must be [A-Za-z0-9._-] with no `..`; ignoring it"
            );
            None
        }
    }
}

/// The v4 tag and asset, or `None` when this deploy does not serve v4.
fn coordinates() -> Option<(String, String)> {
    Some((checked("BODY_BAKE_V4_TAG")?, checked("BODY_BAKE_V4_ASSET")?))
}

/// The object store, from the deployment's existing `AWS_*` contract.
///
/// **`.with_bucket_name` is load-bearing, not redundant.**
/// `AmazonS3Builder::from_env()` walks every `AWS_*` variable and silently drops
/// any whose lowercased name does not parse as one of its config keys. Its
/// bucket key accepts only `aws_bucket`, `aws_bucket_name`, `bucket_name` and
/// `bucket` (`object_store-0.13.2` `src/aws/builder.rs:497`) — so
/// `AWS_S3_BUCKET_NAME`, this workspace's name for it, is discarded with no
/// warning and the build then fails as if the bucket were never configured.
/// The endpoint, key id, secret and default region ARE read by `from_env`
/// (`:492-497`, `aws_endpoint_url` among the accepted endpoint spellings), so
/// the bucket is the only one this has to re-apply.
///
/// Same call shape as [`crate::osm_slab_hydrate`]'s, deliberately: that path is
/// proven against this bucket, and a second spelling of the same handshake is a
/// second thing to get wrong.
fn build_store() -> Option<impl ObjectStore> {
    let cfg = s3_env()?;
    // `from_env()` FIRST so anything else the deployment sets (a session token,
    // say) is still picked up, then the values that matter re-applied from
    // `s3_env` — a later setter overrides what `from_env` parsed.
    //
    // Re-applying them is not belt-and-braces: `from_env()` hands the RAW
    // environment string to the builder, so a quoted `AWS_ENDPOINT_URL` or
    // credential would pass [`missing_vars`] (which reads through
    // `env_var_nonempty`) and still reach the client with its quotes attached,
    // failing later as a bad endpoint or bad credential. Normalising in one
    // place and one place only is what makes the strip real rather than
    // decorative. The process environment itself is never mutated.
    let builder = AmazonS3Builder::from_env()
        .with_bucket_name(cfg.bucket)
        .with_endpoint(cfg.endpoint)
        .with_access_key_id(cfg.key_id)
        .with_secret_access_key(cfg.secret)
        .with_region(cfg.region);

    match builder.build() {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::error!(error = %e, "{LABEL}: S3 client build failed");
            None
        }
    }
}

/// The object-store settings, read once and normalised.
///
/// Split out so the normalisation is testable without constructing a client:
/// the quoting defect this guards is invisible from the outside of
/// [`build_store`].
struct S3Env {
    endpoint: String,
    bucket: String,
    key_id: String,
    secret: String,
    region: String,
}

/// Resolve every object-store value through [`env_var_nonempty`], so each one
/// is trimmed and unquoted. `None` when any required one is absent — the same
/// partial-config-is-no-config rule [`missing_vars`] reports on.
///
/// `AWS_DEFAULT_REGION` is the documented name here; `AWS_REGION` is accepted
/// as the AWS-standard alias, and `"auto"` is the fallback these providers
/// expect — the region is part of the SigV4 credential scope, not an
/// addressing input, so it must be *some* value.
///
/// **Two sets, the `2` set first.** The deployments carry a second, complete
/// object-store set with a `2` suffix (`AWS_ENDPOINT_URL2`,
/// `AWS_S3_BUCKET_NAME2`, `AWS_ACCESS_KEY_ID2`, `AWS_SECRET_ACCESS_KEY2`,
/// `AWS_DEFAULT_REGION2`), and the v4 body bakes are published to that
/// bucket. The `2` set is used when all four of its required values are
/// present; otherwise the unsuffixed set. The sets are never mixed: a key id
/// from one set signed against the other set's bucket fails as a bad
/// signature, which reads like a wrong secret rather than a wrong pairing.
fn s3_env() -> Option<S3Env> {
    s3_env_set("2").or_else(|| s3_env_set(""))
}

/// One complete object-store set, the names carrying `suffix`.
fn s3_env_set(suffix: &str) -> Option<S3Env> {
    let var = |name: &str| env_var_nonempty(&format!("{name}{suffix}"));
    Some(S3Env {
        endpoint: var("AWS_ENDPOINT_URL")?,
        bucket: var("AWS_S3_BUCKET_NAME")?,
        key_id: var("AWS_ACCESS_KEY_ID")?,
        secret: var("AWS_SECRET_ACCESS_KEY")?,
        region: var("AWS_DEFAULT_REGION")
            .or_else(|| var("AWS_REGION"))
            .unwrap_or_else(|| "auto".to_string()),
    })
}

/// Which required v4 variables are absent, so one boot line settles it.
///
/// The object-store names are reported only when NEITHER set is complete,
/// and then by their unsuffixed spelling: a complete `2` set satisfies them.
fn missing_vars() -> Vec<&'static str> {
    let store_ok = s3_env().is_some();
    required_vars()
        .into_iter()
        .filter(|k| {
            if k.starts_with("AWS_") {
                !store_ok && env_var_nonempty(k).is_none()
            } else {
                env_var_nonempty(k).is_none()
            }
        })
        .collect()
}

/// Every input this module requires, set or not.
fn required_vars() -> [&'static str; 6] {
    [
        // v4's own coordinates — the only names this module adds.
        "BODY_BAKE_V4_TAG",
        "BODY_BAKE_V4_ASSET",
        // The deployment's existing object-store contract, shared with every
        // other consumer of this bucket. Not duplicated under a v4 prefix.
        "AWS_ENDPOINT_URL",
        "AWS_S3_BUCKET_NAME",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
    ]
}

/// The v4 cache directory. Its own leaf — `body-v4` — so nothing this module
/// writes can land beside, or overwrite, an artifact of any other generation.
///
/// The temp fallback is absolute on purpose: a relative path would follow the
/// process CWD, so a later `set_current_dir` would silently address a
/// different directory while logging the same string.
fn cache_dir() -> PathBuf {
    if let Some(p) = env_var_nonempty("BODY_BAKE_V4_DIR") {
        return PathBuf::from(p);
    }
    // Deliberately NOT `RAILWAY_VOL`: that variable already steers the map's
    // cache, and a v4 experiment must not be able to move where the map looks.
    // A deploy whose volume is mounted elsewhere sets BODY_BAKE_V4_DIR.
    let vol01 = Path::new("/volume01");
    if vol01.is_dir()
        && !vol01
            .metadata()
            .map(|m| m.permissions().readonly())
            .unwrap_or(true)
    {
        return vol01.join("body-v4");
    }
    std::env::temp_dir().join("q2-body-v4")
}

/// Parse `sha256sum` output: `<hex>  <name>` per line, tolerating the `*name`
/// binary marker.
fn parse_sums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let mut it = line.split_whitespace();
            let hash = it.next()?;
            let name = it.next()?.trim_start_matches('*');
            (hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
                .then(|| (name.to_string(), hash.to_ascii_lowercase()))
        })
        .collect()
}

/// SHA-256 of a file, streamed — the artifact is ~59 MB and must not be read
/// into memory to be hashed.
fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Hydrate the v4 bake and publish its verified path.
///
/// Never panics, never publishes an unverified path, and never touches any
/// other route's artifacts. Called once at boot, before the listener binds.
pub async fn ensure_local() {
    let Some((tag, asset)) = coordinates() else {
        let missing = missing_vars();
        tracing::info!(
            missing = %missing.join(", "),
            "{LABEL}: not configured — /api/bake/v4 answers 503; /helix is unaffected"
        );
        return;
    };

    let dir = cache_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        tracing::error!(dir = %dir.display(), error = %e, "{LABEL}: cannot create cache dir");
        return;
    }
    let dest = dir.join(&asset);
    let lance_root = dir.join("lance");

    // Lance first: a bake lowered on an earlier boot is reopened from its
    // datasets, and neither the `.gz` file nor the object store is read.
    if let Some(sha) = receipt_digest(&dest, &tag)
        && let Some(lowered) = crate::body_v4_lance::open(&lance_root, &sha).await
    {
        tracing::info!(
            nodes = lowered.nodes, %tag,
            "{LABEL}: served from its Lance datasets; object store not contacted"
        );
        let _ = LOWERED.set(lowered);
        return;
    }

    // Then the volume copy. S3 is the hydration source only: a copy that already
    // verified once is checked against the receipt written beside it then, and
    // served without contacting the object store at all.
    if verified_on_volume(&dest, &tag) {
        tracing::info!(
            path = %dest.display(), %tag,
            "{LABEL}: volume copy matches its receipt; object store not contacted"
        );
        if let Some(sha) = receipt_digest(&dest, &tag) {
            lower_and_publish(dest, &lance_root, &sha).await;
        }
        return;
    }

    let missing = missing_vars();
    if !missing.is_empty() {
        tracing::warn!(
            missing = %missing.join(", "),
            "{LABEL}: no verified copy on the volume and no object store to hydrate from; \
             /api/bake/v4 answers 503"
        );
        return;
    }
    let Some(store) = build_store() else {
        return;
    };

    let prefix = format!("q2/bakes/{tag}");
    let Some(want) = fetch_want(&store, &prefix, &asset).await else {
        return;
    };

    // A cache hit is re-verified, not trusted: the failure this guards is a
    // half-written file from a container killed mid-download, which is exactly
    // what a "we already have it" check waves through.
    if dest.is_file() {
        match sha256_file(&dest) {
            Ok(got) if got == want => {
                tracing::info!(path = %dest.display(), "{LABEL}: cache hit, checksum verified");
                write_receipt(&dest, &tag, &want);
                lower_and_publish(dest, &lance_root, &want).await;
                return;
            }
            Ok(got) => {
                tracing::warn!(%got, %want, "{LABEL}: cached copy failed its checksum; discarding");
            }
            Err(e) => {
                tracing::warn!(error = %e, "{LABEL}: cannot hash cached copy; discarding");
            }
        }
        // Delete BEFORE the retry. If the retry also fails, an unverified file
        // must not be left where anything could pick it up.
        let _ = std::fs::remove_file(receipt_path(&dest));
        if let Err(e) = std::fs::remove_file(&dest) {
            tracing::error!(error = %e, "{LABEL}: cannot remove the bad cached copy; refusing");
            return;
        }
    }

    if download_verified(&store, &prefix, &asset, &dest, &want).await {
        tracing::info!(path = %dest.display(), %tag, "{LABEL}: hydrated and verified");
        write_receipt(&dest, &tag, &want);
        lower_and_publish(dest, &lance_root, &want).await;
    }
}

/// Lower the verified file into Lance and serve the read-back; serve the file
/// itself if the lowering or the read-back fails.
///
/// The read-back, not the write, decides: what is served is what a later boot
/// would reopen, so a lowering that wrote something [`crate::body_v4_lance::open`]
/// does not accept never becomes the served copy.
async fn lower_and_publish(dest: PathBuf, lance_root: &Path, sha: &str) {
    let lowered = match std::fs::read(&dest) {
        Ok(gz) => match crate::body_v4_lance::lower(lance_root, sha, &gz).await {
            Ok(()) => crate::body_v4_lance::open(lance_root, sha).await,
            Err(e) => {
                tracing::warn!(error = %e, "{LABEL}: lowering into Lance failed");
                None
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, "{LABEL}: cannot read the verified copy to lower it");
            None
        }
    };
    match lowered {
        Some(l) => {
            tracing::info!(nodes = l.nodes, root = %lance_root.display(), "{LABEL}: lowered into Lance");
            let _ = LOWERED.set(l);
        }
        None => {
            tracing::warn!(path = %dest.display(), "{LABEL}: serving the verified file instead");
        }
    }
    publish(dest);
}

/// Where the receipt for `dest` lives: beside it, same name plus `.verified`.
fn receipt_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".verified");
    PathBuf::from(name)
}

/// Record that `dest` verified against the published digest for `tag`.
///
/// Written only AFTER a successful verification, through a temporary file and a
/// rename, so a receipt never describes a file that did not verify. A failure
/// to write it is logged and costs only the next boot's S3 round trip.
fn write_receipt(dest: &Path, tag: &str, sha: &str) {
    let path = receipt_path(dest);
    let tmp = path.with_extension("verified.part");
    let body = format!("{tag}\n{sha}\n");
    let result = std::fs::write(&tmp, body).and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(path = %path.display(), error = %e, "{LABEL}: cannot write receipt");
    }
}

/// The digest the receipt beside `dest` records, when it was written for `tag`.
fn receipt_digest(dest: &Path, tag: &str) -> Option<String> {
    let receipt = std::fs::read_to_string(receipt_path(dest)).ok()?;
    let mut lines = receipt.lines();
    let (r_tag, r_sha) = (lines.next()?, lines.next()?);
    // A digest this code wrote is 64 hex characters; anything else is a damaged
    // or foreign receipt, treated as absent so the copy is re-verified.
    let well_formed = r_sha.len() == 64 && r_sha.bytes().all(|b| b.is_ascii_hexdigit());
    (r_tag == tag && well_formed).then(|| r_sha.to_string())
}

/// True when `dest` exists, its receipt names `tag`, and the file still hashes
/// to the digest in that receipt.
///
/// The re-hash is the point: a receipt alone would wave through a file that was
/// truncated or overwritten after it verified. A receipt for another tag means
/// the deploy now wants a different bake, which must come from the store.
fn verified_on_volume(dest: &Path, tag: &str) -> bool {
    let Some(r_sha) = receipt_digest(dest, tag) else {
        return false;
    };
    if !dest.is_file() {
        return false;
    }
    match sha256_file(dest) {
        Ok(got) if got == r_sha => true,
        Ok(got) => {
            tracing::warn!(%got, want = %r_sha, "{LABEL}: volume copy no longer matches its receipt");
            false
        }
        Err(e) => {
            tracing::warn!(error = %e, "{LABEL}: cannot hash volume copy");
            false
        }
    }
}

fn publish(path: PathBuf) {
    if VERIFIED.set(path).is_err() {
        tracing::warn!("{LABEL}: hydrate ran twice; keeping the first verified path");
    }
}

/// The pinned digest for `asset`, from the `SHA256SUMS` beside it.
async fn fetch_want(store: &impl ObjectStore, prefix: &str, asset: &str) -> Option<String> {
    let path = object_store::path::Path::from(format!("{prefix}/SHA256SUMS"));
    let bytes = match store.get(&path).await {
        Ok(r) => match r.bytes().await {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(error = %e, "{LABEL}: SHA256SUMS body read failed");
                return None;
            }
        },
        Err(e) => {
            tracing::error!(error = %e, %prefix, "{LABEL}: SHA256SUMS not readable");
            return None;
        }
    };
    let sums = parse_sums(&String::from_utf8_lossy(&bytes));
    match sums.iter().find(|(n, _)| n == asset) {
        Some((_, h)) => Some(h.clone()),
        None => {
            tracing::error!(%asset, %prefix, "{LABEL}: no checksum pinned for this asset; refusing");
            None
        }
    }
}

/// Stream one object to `<dest>.part`, hashing while writing, and rename into
/// place only on a match. A mismatch leaves no file behind.
async fn download_verified(
    store: &impl ObjectStore,
    prefix: &str,
    name: &str,
    dest: &Path,
    want: &str,
) -> bool {
    use futures::StreamExt;
    use std::io::Write;

    let path = object_store::path::Path::from(format!("{prefix}/{name}"));
    let result = match store.get(&path).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(artifact = name, error = %e, "{LABEL}: download failed");
            return false;
        }
    };

    let part = dest.with_extension("part");
    let mut file = match std::fs::File::create(&part) {
        Ok(f) => f,
        Err(e) => {
            tracing::error!(artifact = name, error = %e, "{LABEL}: cannot create .part");
            return false;
        }
    };

    let mut hasher = Sha256::new();
    let mut stream = result.into_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(artifact = name, error = %e, "{LABEL}: stream error");
                let _ = std::fs::remove_file(&part);
                return false;
            }
        };
        hasher.update(&chunk);
        if let Err(e) = file.write_all(&chunk) {
            tracing::error!(artifact = name, error = %e, "{LABEL}: write error");
            let _ = std::fs::remove_file(&part);
            return false;
        }
    }
    if let Err(e) = file.flush() {
        tracing::error!(artifact = name, error = %e, "{LABEL}: flush error");
        let _ = std::fs::remove_file(&part);
        return false;
    }
    drop(file);

    let got = hex::encode(hasher.finalize());
    if got != want {
        tracing::error!(artifact = name, %got, %want, "{LABEL}: checksum mismatch; discarding");
        let _ = std::fs::remove_file(&part);
        return false;
    }
    if let Err(e) = std::fs::rename(&part, dest) {
        tracing::error!(artifact = name, error = %e, "{LABEL}: rename into place failed");
        let _ = std::fs::remove_file(&part);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_validation_rejects_traversal_and_separators() {
        assert!(is_safe_name("fma-body-v4-v1"));
        assert!(is_safe_name("body.20260629c.v6helix.soa.gz"));
        assert!(!is_safe_name("../other-tag"));
        assert!(!is_safe_name("a/b"));
        assert!(!is_safe_name("a\\b"));
        assert!(!is_safe_name(""));
        // A name that is only ALMOST traversal must still pass, or the guard
        // fires on everything and discriminates nothing.
        assert!(is_safe_name("v4.1"));
    }

    #[test]
    fn a_receipted_volume_copy_is_trusted_only_while_it_still_matches() {
        let dir = std::env::temp_dir().join(format!("q2-v4-receipt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("body.soa.gz");

        // No file, no receipt: the store has to be asked.
        assert!(!verified_on_volume(&dest, "tag-a"));

        std::fs::write(&dest, b"verified bytes").unwrap();
        let sha = sha256_file(&dest).unwrap();
        // A file without a receipt never verified as far as this boot knows.
        assert!(!verified_on_volume(&dest, "tag-a"));

        write_receipt(&dest, "tag-a", &sha);
        assert!(
            verified_on_volume(&dest, "tag-a"),
            "receipted copy is served from the volume"
        );
        assert!(
            !verified_on_volume(&dest, "tag-b"),
            "a receipt for another tag must send the deploy back to the store"
        );

        // A damaged receipt (here, a digest ending in a multibyte character)
        // is not a receipt: it must neither verify nor reach a digest slice.
        std::fs::write(receipt_path(&dest), "tag-a\naaaaaaaaaaaaaaa\u{e9}\n").unwrap();
        assert_eq!(receipt_digest(&dest, "tag-a"), None);
        assert!(!verified_on_volume(&dest, "tag-a"));
        write_receipt(&dest, "tag-a", &sha);

        // The file changes after it verified: the receipt must not cover it.
        std::fs::write(&dest, b"truncated").unwrap();
        assert!(!verified_on_volume(&dest, "tag-a"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn there_is_no_default_artifact() {
        // The defect this pins: a first version defaulted to the v3 tag and
        // filename, so the v4 route would have served the v3 bake on any
        // configured deploy. Unset must stay unset.
        // SAFETY: single-threaded test; both variables are removed, not set.
        unsafe {
            std::env::remove_var("BODY_BAKE_V4_TAG");
            std::env::remove_var("BODY_BAKE_V4_ASSET");
        }
        assert!(coordinates().is_none());
    }

    #[test]
    fn a_rejected_tag_does_not_fall_back_to_some_other_bake() {
        // SAFETY: single-threaded test; the variables are removed below.
        unsafe {
            std::env::set_var("BODY_BAKE_V4_TAG", "../secrets");
            std::env::set_var("BODY_BAKE_V4_ASSET", "body.soa.gz");
        }
        assert!(
            coordinates().is_none(),
            "a rejected name must not resolve at all"
        );
        unsafe {
            std::env::remove_var("BODY_BAKE_V4_TAG");
            std::env::remove_var("BODY_BAKE_V4_ASSET");
        }
    }

    #[test]
    fn the_cache_dir_is_v4_specific_and_ignores_the_map_s_volume_variable() {
        // SAFETY: single-threaded test; the variables are restored below.
        unsafe {
            std::env::set_var("BODY_BAKE_V4_DIR", "/tmp/explicit-v4");
            std::env::set_var("RAILWAY_VOL", "/tmp/vol");
        }
        assert_eq!(cache_dir(), PathBuf::from("/tmp/explicit-v4"));
        unsafe { std::env::remove_var("BODY_BAKE_V4_DIR") };
        // With no v4 directory set, RAILWAY_VOL must NOT be consulted — it
        // steers the map's cache, and this path may not move that.
        assert_ne!(cache_dir(), PathBuf::from("/tmp/vol/body-v4"));
        unsafe { std::env::remove_var("RAILWAY_VOL") };
    }

    fn missing_vars_all() -> Vec<&'static str> {
        required_vars().to_vec()
    }

    #[test]
    fn the_module_invents_no_credential_variable() {
        // The defect this pins: an earlier version demanded BODY_BAKE_V4_
        // copies of the endpoint, bucket, key id and secret, so serving one
        // artifact cost four duplicate secrets on a deploy that already had
        // them. The object-store contract must be the deployment's existing
        // AWS_* names; the ONLY names this module adds are v4's own
        // coordinates and its cache directory.
        let required: Vec<&str> = missing_vars_all();
        for k in &required {
            assert!(
                !(k.starts_with("BODY_BAKE_V4_")
                    && (k.contains("ENDPOINT")
                        || k.contains("BUCKET")
                        || k.contains("ACCESS_KEY")
                        || k.contains("SECRET")
                        || k.contains("REGION"))),
                "{k} duplicates a credential the deployment already sets as AWS_*"
            );
        }
        assert!(
            required.contains(&"AWS_S3_BUCKET_NAME"),
            "the bucket must come from the deployment's AWS_S3_BUCKET_NAME"
        );
        assert!(
            required.contains(&"BODY_BAKE_V4_TAG") && required.contains(&"BODY_BAKE_V4_ASSET"),
            "the artifact coordinates must stay v4's own"
        );
        assert_eq!(
            required.len(),
            6,
            "required inputs: 2 v4 coordinates + 4 AWS"
        );
    }

    #[test]
    fn every_object_store_value_is_unquoted_before_it_reaches_the_client() {
        // The defect this pins (CodeRabbit, #153): `env_var_nonempty` stripped
        // quotes on the PRESENCE check while `AmazonS3Builder::from_env()` read
        // the raw environment separately — so a quoted endpoint or credential
        // passed `missing_vars()` and still reached the client quoted, failing
        // later as a bad endpoint or bad credential. Remove the strip in
        // `env_var_nonempty` and this fails on all five fields.
        //
        // SAFETY: single-threaded test; every variable is restored below.
        let _guard = STORE_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let saved = save_store_vars();

        unsafe {
            for k in STORE_VARS {
                std::env::remove_var(format!("{k}2"));
            }
            std::env::set_var("AWS_ENDPOINT_URL", "\"https://example.invalid\"");
            std::env::set_var("AWS_S3_BUCKET_NAME", "\"a-bucket\"");
            std::env::set_var("AWS_ACCESS_KEY_ID", "'a-key'");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "\"  a-secret  \"");
            std::env::set_var("AWS_DEFAULT_REGION", "\"eu-central-1\"");
        }
        let cfg = s3_env().expect("all five are set");
        assert_eq!(cfg.endpoint, "https://example.invalid");
        assert_eq!(cfg.bucket, "a-bucket");
        assert_eq!(cfg.key_id, "a-key");
        assert_eq!(cfg.secret, "a-secret");
        assert_eq!(cfg.region, "eu-central-1");

        // A missing required value is "no S3", never a half-built client.
        unsafe { std::env::remove_var("AWS_SECRET_ACCESS_KEY") };
        assert!(s3_env().is_none(), "partial config must resolve to None");

        restore_store_vars(saved);
    }

    /// Serialises the tests that rewrite the object-store variables: cargo
    /// runs tests on parallel threads, and they share one process environment.
    static STORE_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    const STORE_VARS: [&str; 6] = [
        "AWS_ENDPOINT_URL",
        "AWS_S3_BUCKET_NAME",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_DEFAULT_REGION",
        "AWS_REGION",
    ];

    fn save_store_vars() -> Vec<(String, Option<String>)> {
        STORE_VARS
            .iter()
            .flat_map(|k| [k.to_string(), format!("{k}2")])
            .map(|k| {
                let v = std::env::var(&k).ok();
                (k, v)
            })
            .collect()
    }

    fn restore_store_vars(saved: Vec<(String, Option<String>)>) {
        for (k, v) in saved {
            // SAFETY: single-threaded restore.
            unsafe {
                match v {
                    Some(v) => std::env::set_var(&k, v),
                    None => std::env::remove_var(&k),
                }
            }
        }
    }

    #[test]
    fn the_second_set_is_preferred_and_never_mixed_with_the_first() {
        let _guard = STORE_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let saved = save_store_vars();
        // SAFETY: single-threaded test; every variable is restored below.
        unsafe {
            std::env::set_var("AWS_ENDPOINT_URL", "https://one.invalid");
            std::env::set_var("AWS_S3_BUCKET_NAME", "bucket-one");
            std::env::set_var("AWS_ACCESS_KEY_ID", "key-one");
            std::env::set_var("AWS_SECRET_ACCESS_KEY", "secret-one");
            std::env::set_var("AWS_DEFAULT_REGION", "region-one");
            std::env::set_var("AWS_ENDPOINT_URL2", "https://two.invalid");
            std::env::set_var("AWS_S3_BUCKET_NAME2", "bucket-two");
            std::env::set_var("AWS_ACCESS_KEY_ID2", "key-two");
            std::env::set_var("AWS_SECRET_ACCESS_KEY2", "secret-two");
            std::env::set_var("AWS_DEFAULT_REGION2", "region-two");
            std::env::remove_var("AWS_REGION");
            std::env::remove_var("AWS_REGION2");
        }
        // A complete second set wins, whole.
        let cfg = s3_env().expect("both sets complete");
        assert_eq!(
            (
                cfg.endpoint.as_str(),
                cfg.bucket.as_str(),
                cfg.key_id.as_str()
            ),
            ("https://two.invalid", "bucket-two", "key-two")
        );
        assert_eq!(
            (cfg.secret.as_str(), cfg.region.as_str()),
            ("secret-two", "region-two")
        );

        // An incomplete second set falls back to the first, whole: nothing of
        // the second set may leak into the first set's client.
        unsafe { std::env::remove_var("AWS_SECRET_ACCESS_KEY2") };
        let cfg = s3_env().expect("first set complete");
        assert_eq!(
            (
                cfg.endpoint.as_str(),
                cfg.bucket.as_str(),
                cfg.key_id.as_str()
            ),
            ("https://one.invalid", "bucket-one", "key-one")
        );
        assert_eq!(
            (cfg.secret.as_str(), cfg.region.as_str()),
            ("secret-one", "region-one")
        );

        // Only the second set, complete: no object-store name is reported missing.
        unsafe {
            std::env::set_var("AWS_SECRET_ACCESS_KEY2", "secret-two");
            for k in STORE_VARS {
                std::env::remove_var(k);
            }
        }
        assert_eq!(s3_env().expect("second set complete").bucket, "bucket-two");
        assert!(
            missing_vars().iter().all(|k| !k.starts_with("AWS_")),
            "a complete second set satisfies the object-store requirement"
        );

        // Neither set complete: the unsuffixed names are reported.
        unsafe { std::env::remove_var("AWS_ENDPOINT_URL2") };
        assert!(s3_env().is_none());
        assert!(missing_vars().contains(&"AWS_ENDPOINT_URL"));

        restore_store_vars(saved);
    }

    #[test]
    fn the_region_falls_back_without_inventing_an_endpoint() {
        // SAFETY: single-threaded test; restored below.
        let _guard = STORE_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let saved = (
            std::env::var("AWS_DEFAULT_REGION").ok(),
            std::env::var("AWS_REGION").ok(),
        );
        unsafe {
            std::env::remove_var("AWS_DEFAULT_REGION");
            std::env::set_var("AWS_REGION", "\"us-east-1\"");
        }
        // The alias is honoured...
        assert_eq!(
            env_var_nonempty("AWS_DEFAULT_REGION")
                .or_else(|| env_var_nonempty("AWS_REGION"))
                .unwrap_or_else(|| "auto".to_string()),
            "us-east-1"
        );
        unsafe { std::env::remove_var("AWS_REGION") };
        // ...and with neither set, the scope still gets a value.
        assert_eq!(
            env_var_nonempty("AWS_DEFAULT_REGION")
                .or_else(|| env_var_nonempty("AWS_REGION"))
                .unwrap_or_else(|| "auto".to_string()),
            "auto"
        );
        unsafe {
            if let Some(v) = saved.0 {
                std::env::set_var("AWS_DEFAULT_REGION", v);
            }
            if let Some(v) = saved.1 {
                std::env::set_var("AWS_REGION", v);
            }
        }
    }

    #[test]
    fn nothing_is_served_before_a_verified_hydrate() {
        assert!(verified_path().is_none());
    }

    #[test]
    fn parse_sums_reads_the_sha256sum_format() {
        let text = "  \nabc  short\n\
                    e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  body.soa.gz\n\
                    e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 *other.gz\n";
        let sums = parse_sums(text);
        assert_eq!(sums.len(), 2, "the short-hash line must be rejected");
        assert_eq!(sums[0].0, "body.soa.gz");
        assert_eq!(sums[1].0, "other.gz");
    }
}
