//! Re-key a published BSO2 ver-6 body wire: is_a zipper in the key, part_of
//! zipper in an edge-facet section. Geometry is copied through byte for byte.
//!
//! usage: body_rekey <in.soa> <isa_inclusion.txt> <inclusion.txt> <element_parts.txt>
//!                   <isa_element_parts.txt> <out.soa>
//!
//! # What changes
//!
//! - **Key column** (`16 · n_concepts`, right after the 18-byte header), replaced
//!   in place: `classid (u32 LE) | 12 path bytes`. The path is the concept's
//!   is_a ancestry, one byte per branching level: byte `k` is the 1-based
//!   ordinal of the next node among its siblings (children sorted by FMA
//!   number). `0` ends the path, so an ancestor's key is a byte prefix of its
//!   descendants' keys.
//! - **Edge section**, inserted between `materials_json` and the 12-byte HXFL
//!   trailer: `b"EDG1" | n_concepts u32 | 16 · n_concepts`. Each record is the
//!   same shape, `classid | 12 path bytes`, for the concept's part_of ancestry.
//!   A concept outside the part_of tree gets 16 zero bytes (the dormant value).
//!
//! Readers parse the columns forward up to `materials_json` and read HXFL from
//! the last 12 bytes, and they skip the key column without interpreting it, so
//! the version stays 6 and existing readers render this file unchanged.
//!
//! # Compression and depth
//!
//! Only branching levels of the tree spanned by the baked concepts take a
//! byte: a step `parent -> child` is kept when `parent` has more than one
//! child in that tree, or when `parent` is itself a baked concept (so its key
//! stays a strict prefix of its descendants'). is_a can still need more than
//! 12 bytes; for every 11-byte prefix that has such a concept, byte 12 of every
//! concept sharing that prefix with 12 or more bytes becomes its 1-based
//! ordinal in that group (sorted by full path). Prefix order then holds for
//! the first 11 levels, and keys stay unique; the tool refuses to write a file
//! if any key repeats or any ordinal exceeds 255.

use std::collections::{BTreeMap, HashMap, HashSet};

use lance_graph_contract::canonical_node::NodeGuid;

const CLASSID: u32 = NodeGuid::CLASSID_FMA_V3;
const PATH_BYTES: usize = 12;
const HEADER: usize = 18;
const EDGE_TAG: &[u8; 4] = b"EDG1";

/// child -> parent, refusing a node with two parents.
fn parse_tree(text: &str) -> Result<HashMap<String, String>, String> {
    let mut parent: HashMap<String, String> = HashMap::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 4 {
            continue;
        }
        let (p, c) = (cols[0].to_string(), cols[2].to_string());
        if let Some(old) = parent.get(&c) {
            if *old != p {
                return Err(format!("{c} has two parents: {old} and {p}"));
            }
        }
        parent.insert(c, p);
    }
    Ok(parent)
}

fn fma_number(id: &str) -> u64 {
    id.trim_start_matches("FMA").parse().unwrap_or(u64::MAX)
}

/// Root-to-concept chain, or `None` when the concept is not in the tree.
fn chain(c: &str, parent: &HashMap<String, String>) -> Option<Vec<String>> {
    parent.get(c)?;
    let mut out = vec![c.to_string()];
    let mut seen: HashSet<String> = HashSet::from([c.to_string()]);
    while let Some(p) = parent.get(out.last().unwrap()) {
        if !seen.insert(p.clone()) {
            break;
        }
        out.push(p.clone());
    }
    out.reverse();
    Some(out)
}

/// The 12 path bytes for each concept in `parent`'s tree.
fn zipper(
    concepts: &[String],
    parent: &HashMap<String, String>,
) -> Result<HashMap<String, [u8; PATH_BYTES]>, String> {
    let chains: BTreeMap<&str, Vec<String>> = concepts
        .iter()
        .filter_map(|c| chain(c, parent).map(|ch| (c.as_str(), ch)))
        .collect();
    let targets: HashSet<&str> = chains.keys().copied().collect();
    let mut kids: HashMap<&str, Vec<&str>> = HashMap::new();
    for ch in chains.values() {
        for w in ch.windows(2) {
            let e = kids.entry(w[0].as_str()).or_default();
            if !e.contains(&w[1].as_str()) {
                e.push(w[1].as_str());
            }
        }
    }
    for v in kids.values_mut() {
        v.sort_by_key(|id| (fma_number(id), id.to_string()));
    }
    let mut full: BTreeMap<&str, Vec<u8>> = BTreeMap::new();
    for (&c, ch) in &chains {
        let mut path = Vec::new();
        for w in ch.windows(2) {
            let (a, b) = (w[0].as_str(), w[1].as_str());
            let sibs = &kids[a];
            if sibs.len() > 1 || targets.contains(a) {
                let ord = sibs.iter().position(|s| *s == b).unwrap() + 1;
                let ord = u8::try_from(ord).map_err(|_| format!("{a} has {} children", sibs.len()))?;
                path.push(ord);
            }
        }
        full.insert(c, path);
    }
    // Escape: groups sharing an 11-byte prefix that contain a path longer than 12.
    let prefix = PATH_BYTES - 1;
    let mut groups: BTreeMap<Vec<u8>, Vec<(&str, Vec<u8>)>> = BTreeMap::new();
    for (&c, p) in &full {
        if p.len() >= PATH_BYTES {
            groups.entry(p[..prefix].to_vec()).or_default().push((c, p.clone()));
        }
    }
    let mut escaped: HashMap<&str, u8> = HashMap::new();
    for members in groups.values_mut() {
        if members.iter().any(|(_, p)| p.len() > PATH_BYTES) {
            members.sort_by(|x, y| x.1.cmp(&y.1));
            for (i, (c, _)) in members.iter().enumerate() {
                let ord = u8::try_from(i + 1).map_err(|_| "escape group over 255".to_string())?;
                escaped.insert(c, ord);
            }
        }
    }
    let mut out = HashMap::new();
    for (&c, p) in &full {
        let mut bytes = [0u8; PATH_BYTES];
        let n = p.len().min(PATH_BYTES);
        bytes[..n].copy_from_slice(&p[..n]);
        if let Some(&ord) = escaped.get(c) {
            bytes[prefix] = ord;
        }
        out.insert(c.to_string(), bytes);
    }
    Ok(out)
}

fn record(path: Option<&[u8; PATH_BYTES]>) -> [u8; 16] {
    let mut r = [0u8; 16];
    if let Some(p) = path {
        r[..4].copy_from_slice(&CLASSID.to_le_bytes());
        r[4..].copy_from_slice(p);
    }
    r
}

fn rd_u32(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 7 {
        return Err("usage: body_rekey <in.soa> <isa_inclusion.txt> <inclusion.txt> <element_parts.txt> <isa_element_parts.txt> <out.soa>".into());
    }
    let read = |p: &str| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"));
    let b = std::fs::read(&a[1]).map_err(|e| format!("{}: {e}", a[1]))?;
    if &b[..4] != b"BSO2" || u16::from_le_bytes([b[4], b[5]]) != 6 {
        return Err("expected a BSO2 ver-6 wire".into());
    }
    if &b[b.len() - 12..b.len() - 8] != b"HXFL" {
        return Err("expected the HXFL trailer in the last 12 bytes".into());
    }
    let (nc, nv, nt) = (rd_u32(&b, 6), rd_u32(&b, 10), rd_u32(&b, 14));
    let mut o = HEADER + 16 * nc + nc + nc + 4 * nc + 12 * nc + 8 * nc + 6 * nv + 6 * nv + 4 * nv + 12 * nt;
    let labels_len = rd_u32(&b, o);
    let labels: Vec<String> = serde_json::from_slice(&b[o + 4..o + 4 + labels_len]).map_err(|e| e.to_string())?;
    o += 4 + labels_len;
    o += 4 + rd_u32(&b, o);
    let json_end = o;
    if json_end != b.len() - 12 {
        return Err(format!("unexpected bytes between materials_json and HXFL ({})", b.len() - 12 - json_end));
    }
    if labels.len() != nc {
        return Err(format!("{} labels for {nc} concepts", labels.len()));
    }

    // name -> FMA id, from every table that names concepts.
    let mut by_name: HashMap<String, HashSet<String>> = HashMap::new();
    for p in [&a[2], &a[3]] {
        for line in read(p)?.lines().skip(1) {
            let c: Vec<&str> = line.split('\t').collect();
            if c.len() >= 4 {
                by_name.entry(c[1].into()).or_default().insert(c[0].into());
                by_name.entry(c[3].into()).or_default().insert(c[2].into());
            }
        }
    }
    for p in [&a[4], &a[5]] {
        for line in read(p)?.lines().skip(1) {
            let c: Vec<&str> = line.split('\t').collect();
            if c.len() >= 2 {
                by_name.entry(c[1].into()).or_default().insert(c[0].into());
            }
        }
    }
    let mut ids = Vec::with_capacity(nc);
    for l in &labels {
        match by_name.get(l) {
            Some(s) if s.len() == 1 => ids.push(s.iter().next().unwrap().clone()),
            Some(s) => return Err(format!("label {l:?} names {} FMA ids", s.len())),
            None => return Err(format!("label {l:?} names no FMA id")),
        }
    }

    let isa = zipper(&ids, &parse_tree(&read(&a[2])?)?)?;
    let part_of = zipper(&ids, &parse_tree(&read(&a[3])?)?)?;
    let keys: Vec<[u8; 16]> = ids.iter().map(|c| record(isa.get(c))).collect();
    let edges: Vec<[u8; 16]> = ids.iter().map(|c| record(part_of.get(c))).collect();
    if keys.iter().any(|k| k == &[0u8; 16]) {
        return Err("a concept is missing from the is_a tree".into());
    }
    if keys.iter().collect::<HashSet<_>>().len() != nc {
        return Err("is_a keys are not unique".into());
    }

    let mut out = Vec::with_capacity(b.len() + 8 + 16 * nc);
    out.extend_from_slice(&b[..HEADER]);
    keys.iter().for_each(|k| out.extend_from_slice(k));
    out.extend_from_slice(&b[HEADER + 16 * nc..json_end]);
    out.extend_from_slice(EDGE_TAG);
    out.extend_from_slice(&(nc as u32).to_le_bytes());
    edges.iter().for_each(|e| out.extend_from_slice(e));
    out.extend_from_slice(&b[json_end..]);
    std::fs::write(&a[6], &out).map_err(|e| format!("{}: {e}", a[6]))?;

    let depth = |m: &HashMap<String, [u8; PATH_BYTES]>| {
        m.values().map(|p| p.iter().take_while(|&&x| x != 0).count()).max().unwrap_or(0)
    };
    println!("concepts {nc} | is_a keys unique, max depth {} | part_of edges {} of {nc}, max depth {}",
        depth(&isa), part_of.len(), depth(&part_of));
    println!("wrote {} ({} B, +{} B edge section)", a[6], out.len(), 8 + 16 * nc);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(edges: &[(&str, &str)]) -> HashMap<String, String> {
        let text = std::iter::once("parent id\tparent name\tchild id\tchild name".to_string())
            .chain(edges.iter().map(|(p, c)| format!("{p}\tp\t{c}\tc")))
            .collect::<Vec<_>>()
            .join("\n");
        parse_tree(&text).unwrap()
    }
    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    fn nz(p: &[u8; PATH_BYTES]) -> Vec<u8> {
        p.iter().copied().take_while(|&x| x != 0).collect()
    }

    #[test]
    fn single_child_levels_take_no_byte_and_siblings_are_ordered_by_fma_number() {
        // FMA1 -> FMA2 -> {FMA30, FMA4}: FMA2 is the only child, so it takes no byte.
        let t = tree(&[("FMA1", "FMA2"), ("FMA2", "FMA30"), ("FMA2", "FMA4")]);
        let z = zipper(&ids(&["FMA30", "FMA4"]), &t).unwrap();
        assert_eq!(nz(&z["FMA4"]), vec![1]);
        assert_eq!(nz(&z["FMA30"]), vec![2]);
    }

    #[test]
    fn a_concept_that_is_an_ancestor_is_a_strict_prefix_of_its_descendants() {
        // FMA2 is a concept with a single child: its child still gets a byte.
        let t = tree(&[("FMA1", "FMA2"), ("FMA1", "FMA9"), ("FMA2", "FMA3")]);
        let z = zipper(&ids(&["FMA2", "FMA3", "FMA9"]), &t).unwrap();
        assert_eq!(nz(&z["FMA2"]), vec![1]);
        assert_eq!(nz(&z["FMA3"]), vec![1, 1]);
        assert!(nz(&z["FMA3"]).starts_with(&nz(&z["FMA2"])));
    }

    #[test]
    fn a_concept_outside_the_tree_gets_no_path_and_a_zero_record() {
        let t = tree(&[("FMA1", "FMA2"), ("FMA1", "FMA3")]);
        let z = zipper(&ids(&["FMA2", "FMA77"]), &t).unwrap();
        assert!(!z.contains_key("FMA77"));
        assert_eq!(record(z.get("FMA77")), [0u8; 16]);
        assert_eq!(&record(z.get("FMA2"))[..4], &CLASSID.to_le_bytes());
    }

    #[test]
    fn paths_deeper_than_12_get_unique_ordinals_in_byte_12() {
        // A binary chain 14 levels deep: every level branches (each node has a
        // leaf sibling), so the two deepest concepts need 14 bytes.
        let mut e = Vec::new();
        let mut leaves = Vec::new();
        let name = |i: usize| format!("FMA{}", 100 + i);
        for i in 0..14 {
            e.push((name(i), name(i + 1)));
            e.push((name(i), format!("FMA{}", 900 + i)));
            leaves.push(format!("FMA{}", 900 + i));
        }
        let e: Vec<(&str, &str)> = e.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let t = tree(&e);
        let mut cs = leaves.clone();
        cs.push(name(14));
        let z = zipper(&cs, &t).unwrap();
        let keys: HashSet<_> = cs.iter().map(|c| z[c]).collect();
        assert_eq!(keys.len(), cs.len(), "keys must stay unique after the escape");
        // The first 11 levels are still real path bytes.
        assert_eq!(&z[&name(14)][..11], &[1u8; 11]);
    }

    #[test]
    fn two_parents_are_refused() {
        let text = "h\nFMA1\tp\tFMA3\tc\nFMA2\tp\tFMA3\tc";
        assert!(parse_tree(text).is_err());
    }
}
