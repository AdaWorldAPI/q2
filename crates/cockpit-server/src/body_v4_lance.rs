//! The v4 body bake, lowered into Lance on the persistent volume.
//!
//! [`crate::body_bake_v4`] hydrates the published `.soa.gz` from S3 and checks
//! it against `SHA256SUMS`. This module lowers that verified copy, once, into
//! two Lance datasets beside it, and reopens them on later boots. S3 is the
//! hydration source only; after the first lowering the route is served from
//! Lance and neither S3 nor the `.gz` file is read again.
//!
//! The same recipe `medcare-rs` uses for its OBO, ICD and abnormality bakes
//! (`medcare-nodesoa`): one canonical node per row in a single
//! `FixedSizeBinary(512)` column, written with `Dataset::write` into a
//! content-addressed directory, read back with a row-count check.
//!
//! # The two datasets
//!
//! Both live under `<BODY_BAKE_V4_DIR>/lance/`, named by the first 16 hex
//! digits of the bake's SHA-256, so a different bake lands at a different path
//! and a present path always holds the bake its name says.
//!
//! - `body_v4_<fp>_nodes` — one 512-byte `NodeRow` per concept:
//!   - `key` (0..16) = the concept's key column record (classid + is_a zipper);
//!   - `edges` (16..32) = its `EDG1` record (part_of zipper), zero when the bake
//!     has no `EDG1` section;
//!   - `value` (32..512): material `u8` at 0, layer `u8` at 1, label index
//!     (4 bytes) at 4..8, centroid (12 bytes) at 8..20, vertex range (8 bytes)
//!     at 20..28, copied byte for byte from the bake's columns; the rest zero.
//! - `body_v4_<fp>_wire` — one row, one `LargeBinary` column holding the
//!   published `.soa.gz` bytes, which is what `/api/bake/v4` serves. Kept whole
//!   so the client's decoder and the bake's digest stay exactly as published.
//!
//! # Write safety
//!
//! Each dataset is written into a `.part` directory and renamed into place, so
//! a container killed mid-write never leaves a half-written dataset at the
//! final path. A reopen re-hashes the blob against the digest in its name's
//! source (the receipt) and checks the node count against the blob's header.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arrow::array::{Array, FixedSizeBinaryArray, LargeBinaryArray, RecordBatch};
use arrow::datatypes::{DataType, Field, Schema};
use futures::TryStreamExt;
use lance::dataset::{Dataset, WriteMode, WriteParams};
use lance_graph_contract::canonical_node::NODE_ROW_STRIDE;
use sha2::{Digest, Sha256};

const LABEL: &str = "body bake v4 lance";
const NODE_COLUMN: &str = "node";
const WIRE_COLUMN: &str = "wire";
const HEADER: usize = 18;
const EDGE_TAG: &[u8; 4] = b"EDG1";
const TRAILER: usize = 12;

/// The v4 body as served: the published bytes, and how many concepts the
/// node dataset holds.
pub struct Lowered {
    pub wire: axum::body::Bytes,
    pub nodes: usize,
}

/// Directory names for the bake with digest `sha`.
fn dataset_paths(root: &Path, sha: &str) -> (PathBuf, PathBuf) {
    let fp = &sha[..sha.len().min(16)];
    (
        root.join(format!("body_v4_{fp}_nodes")),
        root.join(format!("body_v4_{fp}_wire")),
    )
}

fn rd_u32(b: &[u8], o: usize) -> Result<usize, String> {
    b.get(o..o + 4)
        .map(|s| u32::from_le_bytes(s.try_into().expect("4 bytes")) as usize)
        .ok_or_else(|| format!("bake truncated at byte {o}"))
}

/// The concept count in a decompressed BSO2 ver-6 wire's header.
fn concept_count(wire: &[u8]) -> Result<usize, String> {
    if wire.get(..4) != Some(b"BSO2".as_slice()) || wire.get(4..6) != Some(&[6, 0][..]) {
        return Err("not a BSO2 ver-6 wire".into());
    }
    rd_u32(wire, 6)
}

/// One 512-byte node per concept, from a decompressed BSO2 ver-6 wire.
///
/// Fails closed: a wire whose column lengths do not add up to its own file
/// length is refused rather than lowered with shifted columns.
fn concept_rows(wire: &[u8]) -> Result<Vec<u8>, String> {
    let nc = concept_count(wire)?;
    let (nv, nt) = (rd_u32(wire, 10)?, rd_u32(wire, 14)?);
    if wire.len() < TRAILER || &wire[wire.len() - TRAILER..wire.len() - 8] != b"HXFL" {
        return Err("expected the HXFL trailer in the last 12 bytes".into());
    }
    let key = HEADER;
    let material = key + 16 * nc;
    let layer = material + nc;
    let label = layer + nc;
    let centroid = label + 4 * nc;
    let vrange = centroid + 12 * nc;
    let mut o = vrange + 8 * nc + 6 * nv + 6 * nv + 4 * nv + 12 * nt;
    o += 4 + rd_u32(wire, o)?; // labels_json
    o += 4 + rd_u32(wire, o)?; // materials_json
    let end = wire.len() - TRAILER;
    let edges = if o == end {
        None
    } else if wire.get(o..o + 4) == Some(EDGE_TAG.as_slice())
        && rd_u32(wire, o + 4)? == nc
        && o + 8 + 16 * nc == end
    {
        Some(o + 8)
    } else {
        return Err(format!(
            "{} unexpected bytes before the HXFL trailer",
            end.saturating_sub(o)
        ));
    };

    let mut rows = vec![0u8; nc * NODE_ROW_STRIDE];
    for (i, row) in rows
        .as_chunks_mut::<NODE_ROW_STRIDE>()
        .0
        .iter_mut()
        .enumerate()
    {
        row[0..16].copy_from_slice(&wire[key + 16 * i..key + 16 * (i + 1)]);
        if let Some(e) = edges {
            row[16..32].copy_from_slice(&wire[e + 16 * i..e + 16 * (i + 1)]);
        }
        let v = &mut row[32..];
        v[0] = wire[material + i];
        v[1] = wire[layer + i];
        v[4..8].copy_from_slice(&wire[label + 4 * i..label + 4 * (i + 1)]);
        v[8..20].copy_from_slice(&wire[centroid + 12 * i..centroid + 12 * (i + 1)]);
        v[20..28].copy_from_slice(&wire[vrange + 8 * i..vrange + 8 * (i + 1)]);
    }
    Ok(rows)
}

fn gunzip(gz: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut out)
        .map_err(|e| format!("gunzip: {e}"))?;
    Ok(out)
}

/// The first [`HEADER`] bytes of the decompressed wire, without decompressing
/// the rest: a reopen needs only the concept count.
fn gunzip_header(gz: &[u8]) -> Result<Vec<u8>, String> {
    let mut head = vec![0u8; HEADER];
    flate2::read::GzDecoder::new(gz)
        .read_exact(&mut head)
        .map_err(|e| format!("gunzip header: {e}"))?;
    Ok(head)
}

/// Write one batch as a fresh dataset at `dest`, through a `.part` directory.
async fn write_dataset(dest: &Path, batch: RecordBatch) -> Result<(), String> {
    let part = dest.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    let schema = batch.schema();
    let uri = part.to_string_lossy().into_owned();
    Dataset::write(
        arrow::array::RecordBatchIterator::new(vec![Ok(batch)], schema),
        &uri,
        Some(WriteParams {
            mode: WriteMode::Create,
            ..Default::default()
        }),
    )
    .await
    .map_err(|e| format!("write {}: {e}", part.display()))?;
    let _ = std::fs::remove_dir_all(dest);
    std::fs::rename(&part, dest).map_err(|e| format!("rename into {}: {e}", dest.display()))
}

async fn read_batches(path: &Path) -> Result<Vec<RecordBatch>, String> {
    let uri = path.to_string_lossy().into_owned();
    let ds = Dataset::open(&uri)
        .await
        .map_err(|e| format!("open {uri}: {e}"))?;
    ds.scan()
        .try_into_stream()
        .await
        .map_err(|e| format!("scan {uri}: {e}"))?
        .try_collect::<Vec<_>>()
        .await
        .map_err(|e| format!("read {uri}: {e}"))
}

/// Lower the verified `.soa.gz` bytes (digest `sha`) into the two datasets
/// under `root`.
pub async fn lower(root: &Path, sha: &str, gz: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("create {}: {e}", root.display()))?;
    let rows = concept_rows(&gunzip(gz)?)?;
    let (nodes_path, wire_path) = dataset_paths(root, sha);

    let node_schema = Arc::new(Schema::new(vec![Field::new(
        NODE_COLUMN,
        DataType::FixedSizeBinary(NODE_ROW_STRIDE as i32),
        false,
    )]));
    let nodes = FixedSizeBinaryArray::try_from_iter(rows.as_chunks::<NODE_ROW_STRIDE>().0.iter())
        .map_err(|e| format!("node column: {e}"))?;
    let batch = RecordBatch::try_new(node_schema, vec![Arc::new(nodes)])
        .map_err(|e| format!("node batch: {e}"))?;
    write_dataset(&nodes_path, batch).await?;

    let wire_schema = Arc::new(Schema::new(vec![Field::new(
        WIRE_COLUMN,
        DataType::LargeBinary,
        false,
    )]));
    let wire = LargeBinaryArray::from_vec(vec![gz]);
    let batch = RecordBatch::try_new(wire_schema, vec![Arc::new(wire)])
        .map_err(|e| format!("wire batch: {e}"))?;
    // The wire dataset is written last: its presence is what [`open`] treats
    // as "lowering finished".
    write_dataset(&wire_path, batch).await
}

/// Reopen the datasets for digest `sha`, or `None` when they are absent or do
/// not check out.
///
/// Checks: the blob hashes to `sha`, and the node dataset holds exactly as many
/// rows as the blob's header declares concepts.
pub async fn open(root: &Path, sha: &str) -> Option<Lowered> {
    let (nodes_path, wire_path) = dataset_paths(root, sha);
    if !wire_path.is_dir() || !nodes_path.is_dir() {
        return None;
    }
    let result: Result<Lowered, String> = async {
        let batches = read_batches(&wire_path).await?;
        let blob = batches
            .iter()
            .find(|b| b.num_rows() > 0)
            .and_then(|b| b.column_by_name(WIRE_COLUMN))
            .and_then(|c| c.as_any().downcast_ref::<LargeBinaryArray>())
            .filter(|a| a.len() == 1)
            .map(|a| a.value(0).to_vec())
            .ok_or("wire dataset does not hold exactly one blob")?;
        let got = hex::encode(Sha256::digest(&blob));
        if got != sha {
            return Err(format!("blob digest {got} does not match {sha}"));
        }
        let want = concept_count(&gunzip_header(&blob)?)?;
        let nodes: usize = read_batches(&nodes_path)
            .await?
            .iter()
            .map(RecordBatch::num_rows)
            .sum();
        if nodes != want {
            return Err(format!("{nodes} node rows for {want} concepts"));
        }
        Ok(Lowered {
            wire: axum::body::Bytes::from(blob),
            nodes,
        })
    }
    .await;
    match result {
        Ok(l) => Some(l),
        Err(e) => {
            tracing::warn!(error = %e, "{LABEL}: datasets do not check out; lowering again");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A minimal BSO2 ver-6 wire: `nc` concepts, no vertices, no triangles.
    fn wire(nc: usize, with_edges: bool) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"BSO2");
        b.extend_from_slice(&6u16.to_le_bytes());
        b.extend_from_slice(&(nc as u32).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        for i in 0..nc {
            b.extend_from_slice(&[0xA0 + i as u8; 16]); // key
        }
        for i in 0..nc {
            b.push(10 + i as u8); // material
        }
        for i in 0..nc {
            b.push(20 + i as u8); // layer
        }
        for i in 0..nc {
            b.extend_from_slice(&(100 + i as u32).to_le_bytes()); // label
        }
        for i in 0..nc {
            b.extend_from_slice(&[0x30 + i as u8; 12]); // centroid
        }
        for i in 0..nc {
            b.extend_from_slice(&[0x40 + i as u8; 8]); // vrange
        }
        for json in [b"[]".as_slice(), b"[]".as_slice()] {
            b.extend_from_slice(&(json.len() as u32).to_le_bytes());
            b.extend_from_slice(json);
        }
        if with_edges {
            b.extend_from_slice(EDGE_TAG);
            b.extend_from_slice(&(nc as u32).to_le_bytes());
            for i in 0..nc {
                b.extend_from_slice(&[0xE0 + i as u8; 16]);
            }
        }
        b.extend_from_slice(b"HXFL");
        b.extend_from_slice(&[0u8; 8]);
        b
    }

    fn gz(bytes: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn each_concept_becomes_one_node_with_its_columns_in_place() {
        let rows = concept_rows(&wire(2, true)).unwrap();
        assert_eq!(rows.len(), 2 * NODE_ROW_STRIDE);
        let r1 = &rows[NODE_ROW_STRIDE..];
        assert_eq!(
            &r1[0..16],
            &[0xA1; 16],
            "key = the concept's own key record"
        );
        assert_eq!(
            &r1[16..32],
            &[0xE1; 16],
            "edges = the concept's own EDG1 record"
        );
        let v = &r1[32..];
        assert_eq!((v[0], v[1]), (11, 21));
        assert_eq!(&v[4..8], &101u32.to_le_bytes());
        assert_eq!(&v[8..20], &[0x31; 12]);
        assert_eq!(&v[20..28], &[0x41; 8]);
        assert!(v[28..].iter().all(|&x| x == 0));
    }

    #[test]
    fn a_bake_without_edges_gets_zero_edge_blocks() {
        let rows = concept_rows(&wire(2, false)).unwrap();
        assert!(rows[16..32].iter().all(|&x| x == 0));
    }

    #[test]
    fn a_wire_whose_columns_do_not_add_up_is_refused() {
        let mut w = wire(2, true);
        let at = w.len() - TRAILER;
        w.insert(at, 0); // one stray byte before the trailer
        assert!(concept_rows(&w).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lowered_bake_reopens_from_lance_and_a_wrong_digest_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let gz = gz(&wire(3, true));
        let sha = hex::encode(Sha256::digest(&gz));

        assert!(
            open(dir.path(), &sha).await.is_none(),
            "nothing lowered yet"
        );
        lower(dir.path(), &sha, &gz).await.unwrap();

        let l = open(dir.path(), &sha)
            .await
            .expect("lowered datasets reopen");
        assert_eq!(l.nodes, 3);
        assert_eq!(
            &l.wire[..],
            &gz[..],
            "the served bytes are the published bytes"
        );

        // The node dataset holds the same rows `concept_rows` built.
        let (nodes_path, _) = dataset_paths(dir.path(), &sha);
        let batches = read_batches(&nodes_path).await.unwrap();
        let col = batches[0]
            .column_by_name(NODE_COLUMN)
            .unwrap()
            .as_any()
            .downcast_ref::<FixedSizeBinaryArray>()
            .unwrap();
        assert_eq!(
            col.value(2),
            &concept_rows(&wire(3, true)).unwrap()[2 * NODE_ROW_STRIDE..]
        );

        // A digest the blob does not hash to is refused, even at a matching
        // path: re-point the name and check `open` does not trust it.
        let fake = format!("{}{}", &sha[..16], "0".repeat(48));
        assert!(open(dir.path(), &fake).await.is_none());
    }
}
