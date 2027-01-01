//! What the OSINT graph looks like from one place in it.
//!
//! The other two views show all of it at once. This one shows an entity in the middle and around it what has to do with
//! it: near what is a short way off, far what is far, and only as much as one can read. Going to one of those makes it
//! the middle.
//!
//! The graph is the same `OSO1` buffer that the browser gets from `/osint.soa` (see `osint_gotham::osint_soa_bytes`);
//! a place is the index of a node in it. The walk is [`helix::frame`]. What is decided here is how long a tie is.
//!
//! ## How long a tie is
//!
//! Who made something is closer to it than what is merely connected with it, see [`close`]. And a tie of somebody who
//! has very many says less about each of them: every tie gets longer with the number of ties at both of its ends.
//! Without that everything would be two steps from everything through the same few hubs. Only the middle does not count
//! there: who stands at a hub is there to look at what it has.
//!
//! ## What is beyond
//!
//! Further than the rim there is no single thing to be read any more, but there are still the families: who is tied among
//! themselves more than chance would have it ([`families`]). A frame says which family the middle belongs to, and the
//! families next to it, each by the name of whoever has the most ties within it. Going there is a way out of what is near.
//!
//! All ties of the base graph have the same certainty, 0.8, so it can say nothing about how close two things are.

mod romanesco;

pub use romanesco::Bud;

use helix::frame::{Reach, Tie, around, long, turn};
use lance_graph_contract::families;
use serde::Serialize;

/// Entities have a class below this; above are the values and axes of the schema, which are no places here.
const ENTITIES: u8 = 5;
/// What the graph is about.
const SYSTEM: u8 = 0;
/// How much longer a tie gets with the ties at its ends.
const CROWD: f32 = 0.12;
/// So many families beyond the rim at most.
const BEYOND: usize = 6;
/// So many found names at most.
const FOUND: usize = 12;

/// How the kinds of ties between entities are spoken of, from the one that has the tie and from the other, and how close
/// two things are by it: a share of the radius. `None` for the scaffold and the facets.
const fn close(rel: u8) -> Option<(&'static str, &'static str, f32)> {
    Some(match rel {
        2 => ("connected to", "connected to", 0.42),
        // These run from who did it to the system, whatever their names in the harvest say.
        3 => ("developed", "developed by", 0.3),
        4 => ("deploys", "deployed by", 0.3),
        5 => ("linked to", "linked to", 0.34),
        6 => ("used in", "uses", 0.38),
        7 => ("part of", "has", 0.34),
        9 => ("related to", "related to", 0.46),
        _ => return None,
    })
}

#[derive(Debug)]
struct Entity {
    class: u8,
    label: String,
    /// To whom, by which relation, and whether it is theirs.
    ties: Vec<(u16, u8, bool)>,
}

/// The graph, from the bytes that `/osint.soa` serves.
#[derive(Debug)]
pub struct Graph {
    all: Vec<Entity>,
    /// The family of each node; who is tied to nobody is alone in one.
    of: Vec<usize>,
    families: Vec<Members>,
}

/// Those who belong together.
#[derive(Debug, Default)]
struct Members {
    /// Who has the most ties within it.
    hub: u16,
    size: usize,
    /// The families it is tied to and by how many ties, most first.
    next: Vec<(usize, usize)>,
}

/// A thing that can be gone to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Place<'a> {
    pub address: u16,
    pub label: &'a str,
    pub class: u8,
    /// How many ties it has in all.
    pub ties: usize,
}

/// A family, by the one in it with the most ties.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Family<'a> {
    #[serde(flatten)]
    pub hub: Place<'a>,
    /// How many belong to it.
    pub size: usize,
    /// How many ties lead there from the family of the middle; for that one itself, 0.
    pub across: usize,
    /// In which direction it lies, in turns.
    pub turn: f32,
}

/// A place in a frame.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Near<'a> {
    #[serde(flatten)]
    pub place: Place<'a>,
    /// How it is tied to `through`, as said of `through`: it "developed" this.
    pub tie: &'static str,
    /// What it was reached through: before it in the frame, or the middle.
    pub through: u16,
    /// Between the middle, 0, and the rim, 1.
    pub r: f32,
    /// In which direction, in turns.
    pub turn: f32,
    /// 0 near, 1 further off, 2 at the rim.
    pub ring: usize,
    /// Whether it belongs to the same family as the middle.
    pub kin: bool,
}

/// One place and what lies around it, the nearest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Frame<'a> {
    #[serde(flatten)]
    pub middle: Place<'a>,
    pub around: Vec<Near<'a>>,
    /// The family of the middle, if it is not alone.
    pub family: Option<Family<'a>>,
    /// The families next to that one that do not show in what is around, the one with the most ties to it first.
    pub beyond: Vec<Family<'a>>,
}

/// Takes the next bytes off a buffer.
fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    let (head, rest) = bytes
        .split_at_checked(n)
        .ok_or("the graph ends too early")?;
    *bytes = rest;
    Ok(head)
}

fn number(bytes: &mut &[u8]) -> Result<usize, String> {
    let b = take(bytes, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

impl Graph {
    /// Reads `OSO1`: magic, the numbers of nodes and edges, 17 bytes a node (guid and class), 5 bytes an edge (from, to,
    /// relation), then the labels with their lengths. What follows is not read.
    ///
    /// # Errors
    /// Those are no such bytes, in words.
    pub fn read(mut bytes: &[u8]) -> Result<Self, String> {
        if take(&mut bytes, 4)? != b"OSO1" {
            return Err("that is no OSO1 graph".into());
        }
        let (nodes, edges) = (number(&mut bytes)?, number(&mut bytes)?);
        if nodes > usize::from(u16::MAX) + 1 {
            return Err("an edge could not name all of these nodes".into());
        }
        let nodes_at = take(&mut bytes, nodes * 17)?;
        let edges_at = take(
            &mut bytes,
            edges.checked_mul(5).ok_or("the graph ends too early")?,
        )?;
        let mut all = Vec::with_capacity(nodes);
        for node in nodes_at.as_chunks::<17>().0 {
            let length = usize::from(take(&mut bytes, 1)?[0]);
            let label = String::from_utf8_lossy(take(&mut bytes, length)?).into_owned();
            all.push(Entity {
                class: node[16],
                label,
                ties: Vec::new(),
            });
        }
        for e in edges_at.as_chunks::<5>().0 {
            let (from, to, rel) = (
                u16::from_le_bytes([e[0], e[1]]),
                u16::from_le_bytes([e[2], e[3]]),
                e[4],
            );
            let is = |at: u16| {
                all.get(usize::from(at))
                    .is_some_and(|n: &Entity| n.class < ENTITIES)
            };
            // The same is often said twice, and nothing is tied to itself.
            let new = from != to
                && close(rel).is_some()
                && is(from)
                && is(to)
                && !all[usize::from(from)].ties.contains(&(to, rel, true));
            if new {
                all[usize::from(from)].ties.push((to, rel, true));
                all[usize::from(to)].ties.push((from, rel, false));
            }
        }
        let (of, families) = belongs(&all);
        Ok(Self { all, of, families })
    }

    fn family(&self, at: usize, across: usize) -> Option<Family<'_>> {
        let f = &self.families[at];
        Some(Family {
            hub: self.place(f.hub)?,
            size: f.size,
            across,
            turn: turn(u32::from(f.hub)),
        })
    }

    fn entity(&self, at: u16) -> Option<&Entity> {
        self.all.get(usize::from(at)).filter(|n| n.class < ENTITIES)
    }

    fn place(&self, at: u16) -> Option<Place<'_>> {
        self.entity(at).map(|n| Place {
            address: at,
            label: &n.label,
            class: n.class,
            ties: n.ties.len(),
        })
    }

    fn places(&self) -> impl Iterator<Item = Place<'_>> {
        (0..self.all.len()).filter_map(|at| self.place(u16::try_from(at).ok()?))
    }

    /// Where to begin: the system with the most ties, or whatever has the most if there is no system; `None` if there is
    /// nothing at all.
    #[must_use]
    pub fn begins(&self) -> Option<u16> {
        self.places()
            .max_by_key(|p| (p.class == SYSTEM, p.ties, std::cmp::Reverse(p.address)))
            .map(|p| p.address)
    }

    /// The entities with this in their name; those that begin with it first, and of those the ones with the most ties.
    #[must_use]
    pub fn finds(&self, text: &str) -> Vec<Place<'_>> {
        let text = text.trim().to_lowercase();
        if text.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<_> = self
            .places()
            .filter_map(|p| Some((p.label.to_lowercase().find(&text)?, p)))
            .collect();
        found.sort_by_key(|(at, p)| (*at > 0, std::cmp::Reverse(p.ties), p.address));
        found.into_iter().take(FOUND).map(|(_, p)| p).collect()
    }

    /// Who this one is tied to, once for each tie.
    fn links_of(&self, at: u16) -> impl Iterator<Item = u16> {
        self.all[usize::from(at)].ties.iter().map(|(to, ..)| *to)
    }

    /// The ties of everybody, each as strong as any other.
    fn links(&self) -> families::Ties {
        links(&self.all)
    }

    fn ties(&self, at: u16, middle: u16) -> impl Iterator<Item = Tie<u16, &'static str>> {
        let here = &self.all[usize::from(at)].ties;
        let ours = if at == middle { 1 } else { here.len() };
        here.iter().filter_map(move |(to, rel, theirs)| {
            let (says, back, share) = close(*rel)?;
            let crowd = (ours * self.all[usize::from(*to)].ties.len()) as f32;
            Some(Tie {
                to: *to,
                kind: if *theirs { says } else { back },
                far: long(share) + CROWD * crowd.ln(),
            })
        })
    }

    /// What lies around this entity; `None` if there is none at that address.
    #[must_use]
    pub fn frame(&self, at: u16) -> Option<Frame<'_>> {
        let middle = self.place(at)?;
        let ours = self.of[usize::from(at)];
        let seen = around(at, &Reach::default(), |here| self.ties(here, at));
        let near = seen.into_iter().filter_map(|s| {
            let (r, place) = (s.r(), self.place(s.at)?);
            Some(Near {
                place,
                tie: s.kind,
                through: s.through,
                r,
                turn: turn(u32::from(s.at)),
                ring: s.ring,
                kin: self.of[usize::from(s.at)] == ours,
            })
        });
        let around: Vec<_> = near.collect();
        let shows = |f: usize| {
            around
                .iter()
                .any(|n| self.of[usize::from(n.place.address)] == f)
        };
        let beyond = self.families[ours]
            .next
            .iter()
            .filter(|(f, _)| !shows(*f))
            .take(BEYOND)
            .filter_map(|(f, across)| self.family(*f, *across))
            .collect();
        Some(Frame {
            middle,
            around,
            family: self.family(ours, 0).filter(|f| f.size > 1),
            beyond,
        })
    }
}

fn links(all: &[Entity]) -> families::Ties {
    let of = |n: &Entity| {
        n.ties
            .iter()
            .map(|(to, ..)| (usize::from(*to), 1.0))
            .collect()
    };
    all.iter().map(of).collect()
}

/// Who belongs to which family, and the families.
fn belongs(all: &[Entity]) -> (Vec<usize>, Vec<Members>) {
    let ties = links(all);
    let found = families::detect(ties.clone());
    let last = found.levels.last().map_or(&[][..], Vec::as_slice);
    let of: Vec<usize> = families::connected(&ties, last)
        .into_iter()
        .map(|f| f as usize)
        .collect();
    let many = of.iter().max().map_or(0, |f| f + 1);
    let mut families: Vec<Members> = (0..many).map(|_| Members::default()).collect();
    let mut most = vec![0; many];
    for (at, n) in all.iter().enumerate() {
        let here = of[at];
        let to = |f: usize| {
            n.ties
                .iter()
                .filter(|(to, ..)| of[usize::from(*to)] == f)
                .count()
        };
        let family = &mut families[here];
        if family.size == 0 || to(here) > most[here] {
            (family.hub, most[here]) = (at as u16, to(here));
        }
        family.size += 1;
        family.next.extend(
            n.ties
                .iter()
                .map(|(to, ..)| (of[usize::from(*to)], 1))
                .filter(|(f, _)| *f != here),
        );
    }
    for family in &mut families {
        family.next.sort_unstable();
        family.next.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            kept.1 += usize::from(same);
            same
        });
        family
            .next
            .sort_by_key(|(f, across)| (std::cmp::Reverse(*across), *f));
    }
    (of, families)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The graph that is in the repository, as it is served when there is no newer one.
    pub(crate) fn real() -> Graph {
        Graph::read(include_bytes!(
            "../../cockpit-server/assets/osint_scene.soa"
        ))
        .unwrap()
    }

    /// Entities with these classes, named by their address, and these ties.
    pub(crate) fn made(classes: &[u8], ties: &[(u16, u16, u8)]) -> Vec<u8> {
        let mut out = b"OSO1".to_vec();
        out.extend((classes.len() as u32).to_le_bytes());
        out.extend((ties.len() as u32).to_le_bytes());
        classes
            .iter()
            .for_each(|c| out.extend([&[0; 16][..], &[*c]].concat()));
        ties.iter().for_each(|(a, b, rel)| {
            out.extend([&a.to_le_bytes()[..], &b.to_le_bytes(), &[*rel]].concat())
        });
        (0..classes.len())
            .for_each(|at| out.extend([&[3][..], format!("n{at:02}").as_bytes()].concat()));
        out
    }

    #[test]
    fn who_made_it_is_nearer_than_what_it_is_connected_with_and_both_say_so() {
        let graph = Graph::read(&made(
            &[0, 1, 2, 0],
            &[
                (0, 1, 3),
                (0, 2, 2),
                (0, 3, 2),
                (1, 2, 1),
                (0, 1, 3),
                (0, 0, 2),
            ],
        ))
        .unwrap();
        let frame = graph.frame(0).unwrap();
        assert_eq!(
            frame
                .around
                .iter()
                .map(|n| (n.place.label, n.tie))
                .collect::<Vec<_>>(),
            [
                ("n01", "developed"),
                ("n02", "connected to"),
                ("n03", "connected to")
            ]
        );
        assert_eq!(
            (frame.middle.ties, graph.place(1).unwrap().ties),
            (3, 1),
            "said twice is said once, and the scaffold is none"
        );
        assert_eq!(graph.frame(1).unwrap().around[0].tie, "developed by");
    }

    #[test]
    fn who_has_very_many_ties_is_further_from_each() {
        // 0 is tied to 1 and to 2, and 2 to thirty others as well.
        let others: Vec<_> = (3..33).map(|k| (2, k, 2)).collect();
        let graph = Graph::read(&made(
            &[0; 33],
            &[&[(0, 1, 2), (0, 2, 2)], &others[..]].concat(),
        ))
        .unwrap();
        let frame = graph.frame(0).unwrap();
        assert_eq!(
            (frame.around[0].place.address, frame.around[1].place.address),
            (1, 2)
        );
        assert!(frame.around[1].r > frame.around[0].r + 0.1);
        // Who stands at 2 sees what it has as near as anybody would.
        let hub = graph.frame(2).unwrap();
        assert!(hub.around[0].ring == 0 && hub.around[0].r < 0.43);
    }

    #[test]
    fn beyond_the_rim_are_the_families_next_to_ours() {
        // Three groups of five in a row, 0..5, 5..10 and 10..15, each around its third, and one tied to nobody.
        let mut ties = Vec::new();
        for g in [0, 5, 10] {
            ties.extend([0, 1, 3, 4].map(|k| (g + 2, g + k, 2)));
            ties.extend([(0, 1), (1, 3), (3, 4), (4, 0)].map(|(a, b)| (g + a, g + b, 2)));
        }
        ties.extend([(4, 5, 2), (8, 10, 2), (9, 11, 2)]);
        let graph = Graph::read(&made(&[0; 16], &ties)).unwrap();
        let says = |f: &Family| (f.hub.address, f.size, f.across);
        let far = graph.frame(14).unwrap();
        assert_eq!(says(far.family.as_ref().unwrap()), (12, 5, 0));
        for n in &far.around {
            assert_eq!(n.kin, n.place.address >= 10, "{}", n.place.address);
        }
        let between = &graph.families[graph.of[5]];
        assert_eq!(between.next, [(graph.of[10], 2), (graph.of[0], 1)]);
        // What is in view is not beyond as well.
        for at in 0..15 {
            let frame = graph.frame(at).unwrap();
            let shown: Vec<_> = frame
                .around
                .iter()
                .map(|n| graph.of[usize::from(n.place.address)])
                .collect();
            let next = &graph.families[graph.of[usize::from(at)]].next;
            let expected: Vec<_> = next
                .iter()
                .filter(|(f, _)| !shown.contains(f))
                .map(|(f, n)| (graph.families[*f].hub, 5, *n))
                .collect();
            assert_eq!(frame.beyond.iter().map(says).collect::<Vec<_>>(), expected);
        }
        let alone = graph.frame(15).unwrap();
        assert!(alone.family.is_none() && alone.beyond.is_empty());
    }

    #[test]
    fn the_real_graph_has_families_worth_going_to() {
        let graph = real();
        let sizes: Vec<_> = graph
            .families
            .iter()
            .map(|f| f.size)
            .filter(|n| *n > 1)
            .collect();
        assert!((10..40).contains(&sizes.len()), "{sizes:?}");
        // Who made something belongs with it.
        let of = |name: &str| graph.of[usize::from(graph.finds(name)[0].address)];
        assert_eq!(of("Apple"), of("Siri"));
        let frames: Vec<_> = graph
            .places()
            .filter(|p| p.ties > 0)
            .map(|p| graph.frame(p.address).unwrap())
            .collect();
        let with = frames.iter().filter(|f| !f.beyond.is_empty()).count();
        assert!(with * 2 > frames.len(), "{with} of {}", frames.len());
        assert!(frames.iter().all(|f| f.beyond.len() <= BEYOND));
    }

    #[test]
    fn the_schema_is_no_place() {
        let graph = Graph::read(&made(&[0, 5, 6, 0], &[(0, 1, 2), (0, 3, 10), (0, 3, 8)])).unwrap();
        assert!(graph.frame(0).unwrap().around.is_empty());
        assert!(graph.frame(1).is_none() && graph.frame(2).is_none() && graph.frame(4).is_none());
        assert_eq!(
            graph
                .finds("n0")
                .iter()
                .map(|p| p.address)
                .collect::<Vec<_>>(),
            [0, 3]
        );
    }

    #[test]
    fn what_is_cut_off_is_refused() {
        let whole = made(&[0, 1], &[(0, 1, 3)]);
        assert!(Graph::read(&whole).is_ok());
        assert!((0..whole.len()).all(|n| Graph::read(&whole[..n]).is_err()));
        assert!(Graph::read(&[b"OSO1", &[255; 8][..]].concat()).is_err());
        // An edge to nobody is none.
        assert!(
            Graph::read(&made(&[0], &[(0, 9, 3)]))
                .unwrap()
                .frame(0)
                .unwrap()
                .around
                .is_empty()
        );
    }

    #[test]
    fn from_everywhere_in_the_real_graph_there_is_something_to_read_and_never_too_much() {
        let graph = real();
        let all: Vec<u16> = graph.places().map(|p| p.address).collect();
        assert!(all.len() > 500);
        let mut alone = 0;
        for at in &all {
            let frame = graph.frame(*at).unwrap();
            alone += usize::from(frame.around.is_empty());
            assert_eq!(frame.around.is_empty(), frame.middle.ties == 0);
            assert!(
                frame.around.len() <= 24
                    && frame
                        .around
                        .iter()
                        .all(|n| n.r < 0.96 && !n.place.label.is_empty())
            );
            // Small enough to be sent at every step.
            assert!(serde_json::to_string(&frame).unwrap().len() < 6_000);
        }
        assert!(
            alone * 5 < all.len(),
            "{alone} of {} have no ties",
            all.len()
        );
    }

    #[test]
    fn it_is_said_the_right_way_round() {
        let graph = real();
        let at = |name: &str| graph.finds(name)[0].address;
        let tie = |from: u16, to: u16| {
            graph
                .ties(from, from)
                .filter(|t| t.to == to)
                .map(|t| t.kind)
                .collect::<Vec<_>>()
        };
        assert!(tie(at("Apple"), at("Siri")).contains(&"developed"));
        assert!(tie(at("Siri"), at("Apple")).contains(&"developed by"));
        assert!(tie(at("Lavender"), at("Palestine")).contains(&"used in"));
    }

    #[test]
    fn one_gets_from_the_beginning_to_most_of_the_graph_by_going_from_frame_to_frame() {
        let graph = real();
        let begins = graph.begins().unwrap();
        let (mut been, mut open) = (std::collections::BTreeSet::from([begins]), vec![begins]);
        while let Some(at) = open.pop() {
            open.extend(
                graph
                    .frame(at)
                    .unwrap()
                    .around
                    .iter()
                    .map(|n| n.place.address)
                    .filter(|a| been.insert(*a)),
            );
        }
        let tied = graph.places().filter(|p| p.ties > 0).count();
        assert!(been.len() * 10 > tied * 8, "{} of {tied}", been.len());
    }
}
