//! All of the graph at once, as a romanesco: a head of families, each a head of smaller ones, down to the entities.
//!
//! The families come in levels ([`lance_graph_contract::families`]), and [`helix::floret`] says where the parts of a head
//! stand. So the same picture is there at every depth, and one can go into any part of it and have a whole one again.
//!
//! This is for people. What is said about a graph to a program is a [`Frame`](crate::Frame), which has the same families.

use helix::floret::head;
use lance_graph_contract::families::{self, Families};
use serde::Serialize;

use crate::{Graph, Place};

/// A part of the romanesco: an entity, or a family with parts of its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bud<'a> {
    /// The entity, or whoever has the most ties within the family.
    #[serde(flatten)]
    pub place: Place<'a>,
    /// How many entities there are in it.
    pub size: usize,
    /// Where it stands, in the unit disk of what it is a part of.
    pub x: f32,
    pub y: f32,
    pub r: f32,
    /// What it is made of, the smallest first, which are at the tip; nothing if it is an entity.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Bud<'a>>,
}

/// A head has at least so many parts, if there are that many in it. Otherwise its largest part opens up into it: two
/// families of which one has nearly everybody are not worth a step of their own.
const FEW: usize = 7;

/// So many digits are enough for a picture that is gone into three times.
fn short(n: f32) -> f32 {
    (n * 10_000.0).round() / 10_000.0
}

impl Graph {
    /// Everybody who is tied to somebody. `None` if nobody is.
    #[must_use]
    pub fn romanesco(&self) -> Option<Bud<'_>> {
        let ties = self.links();
        let Families { levels, .. } = families::detect(ties.clone());
        // The coarsest first. Each level holds the next, also once they are taken apart where they do not hang together.
        let mut levels: Vec<Vec<u32>> = levels
            .iter()
            .rev()
            .map(|of| families::connected(&ties, of))
            .collect();
        levels.dedup();
        let all = self.places().filter(|p| p.ties > 0).collect();
        self.grow(all, &levels)
    }

    /// One head of these, made of the families of the first level that parts them.
    fn grow<'a>(&'a self, mut of: Vec<Place<'a>>, levels: &[Vec<u32>]) -> Option<Bud<'a>> {
        let (size, whole) = (of.len(), |parts| Bud {
            place: Place {
                address: 0,
                label: "",
                class: 0,
                ties: 0,
            },
            size: 0,
            x: 0.0,
            y: 0.0,
            r: 1.0,
            parts,
        });
        let first = of.first()?.clone();
        if size == 1 {
            return Some(Bud {
                place: first,
                size,
                ..whole(Vec::new())
            });
        }
        let mut parts = Vec::new();
        if let Some((level, finer)) = levels.split_first() {
            let family = |p: &Place| level[usize::from(p.address)];
            of.sort_by_key(|p| (family(p), p.address));
            if family(&of[0]) == family(&of[size - 1]) {
                return self.grow(of, finer);
            }
            parts.extend(
                of.chunk_by(|a, b| family(a) == family(b))
                    .filter_map(|f| self.grow(f.to_vec(), finer)),
            );
        } else {
            parts.extend(of.iter().filter_map(|p| self.grow(vec![p.clone()], &[])));
        }
        while parts.len() < FEW {
            let most = (0..parts.len()).max_by_key(|k| parts[*k].size);
            let Some(k) = most.filter(|k| !parts[*k].parts.is_empty()) else {
                break;
            };
            let open = parts.remove(k);
            parts.extend(open.parts);
        }
        // Who has more is larger, but so that the smallest can still be seen beside the largest.
        let radius = |b: &Bud| match b.size {
            1 => 1.0 + 0.12 * (b.place.ties as f32).ln(),
            n => 1.25 * (n as f32).powf(0.36),
        };
        parts.sort_by(|a, b| {
            radius(a)
                .total_cmp(&radius(b))
                .then(a.place.address.cmp(&b.place.address))
        });
        let radii: Vec<f32> = parts.iter().map(radius).collect();
        for (part, at) in parts.iter_mut().zip(head(&radii)) {
            (part.x, part.y, part.r) = (short(at.x), short(at.y), short(at.r));
        }
        of.sort_unstable_by_key(|p| p.address);
        let within = |p: &Place| {
            self.links_of(p.address)
                .filter(|to| of.binary_search_by_key(to, |q| q.address).is_ok())
                .count()
        };
        let hub = of
            .iter()
            .max_by_key(|p| (within(p), std::cmp::Reverse(p.address)))?
            .clone();
        Some(Bud {
            place: hub,
            size,
            ..whole(parts)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{made, real};

    fn leaves(bud: &Bud, out: &mut Vec<u16>) {
        if bud.parts.is_empty() {
            out.push(bud.place.address);
        }
        bud.parts.iter().for_each(|b| leaves(b, out));
    }

    fn depth(bud: &Bud) -> usize {
        1 + bud.parts.iter().map(depth).max().unwrap_or(0)
    }

    fn each<'a, 'b>(bud: &'b Bud<'a>, says: &mut impl FnMut(&'b Bud<'a>)) {
        says(bud);
        bud.parts.iter().for_each(|b| each(b, says));
    }

    #[test]
    fn everybody_with_a_tie_is_in_it_once() {
        let graph = real();
        let all = graph.romanesco().unwrap();
        let mut found = Vec::new();
        leaves(&all, &mut found);
        found.sort_unstable();
        let tied: Vec<_> = graph
            .places()
            .filter(|p| p.ties > 0)
            .map(|p| p.address)
            .collect();
        assert_eq!(found, tied);
        assert_eq!(all.size, tied.len());
    }

    #[test]
    fn there_are_heads_in_heads() {
        let graph = real();
        let all = graph.romanesco().unwrap();
        assert!(depth(&all) >= 4, "{}", depth(&all));
        each(&all, &mut |b| {
            assert!(b.parts.len() >= FEW.min(b.size) || b.size == 1);
            assert_eq!(b.size, b.parts.iter().map(|p| p.size).sum::<usize>().max(1));
            assert!(b.x.hypot(b.y) + b.r < 1.001);
            assert!(b.parts.iter().all(|p| p.r > 0.0));
            assert!(b.parts.windows(2).all(|two| two[0].r <= two[1].r));
            let mut within = Vec::new();
            leaves(b, &mut within);
            assert!(
                within.contains(&b.place.address),
                "named after somebody in it"
            );
        });
    }

    #[test]
    fn its_first_parts_are_the_families_of_a_frame() {
        let graph = real();
        let all = graph.romanesco().unwrap();
        for part in &all.parts {
            let family = graph.frame(part.place.address).unwrap().family.unwrap();
            assert_eq!((family.hub, family.size), (part.place.clone(), part.size));
        }
        assert!(all.parts.len() > 10);
    }

    #[test]
    fn a_graph_without_ties_has_none() {
        assert!(
            Graph::read(&made(&[0, 0], &[]))
                .unwrap()
                .romanesco()
                .is_none()
        );
        let two = Graph::read(&made(&[0, 0, 0], &[(0, 2, 2)])).unwrap();
        let head = two.romanesco().unwrap();
        assert_eq!((head.size, head.parts.len()), (2, 2));
        assert!(head.parts.iter().all(|p| p.r > 0.5));
    }

    #[test]
    fn it_is_small_enough_to_be_sent() {
        let sent = serde_json::to_string(&real().romanesco().unwrap()).unwrap();
        assert!(sent.len() < 120_000, "{}", sent.len());
    }
}
