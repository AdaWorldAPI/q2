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
//! All ties of the base graph have the same certainty, 0.8, so it can say nothing about how close two things are.

use helix::frame::{Reach, Tie, around, long, turn};
use serde::Serialize;

/// Entities have a class below this; above are the values and axes of the schema, which are no places here.
const ENTITIES: u8 = 5;
/// What the graph is about.
const SYSTEM: u8 = 0;
/// How much longer a tie gets with the ties at its ends.
const CROWD: f32 = 0.12;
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
pub struct Graph(Vec<Entity>);

/// A thing that can be gone to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Place<'a> {
    pub address: u16,
    pub label: &'a str,
    pub class: u8,
    /// How many ties it has in all.
    pub ties: usize,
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
}

/// One place and what lies around it, the nearest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Frame<'a> {
    #[serde(flatten)]
    pub middle: Place<'a>,
    pub around: Vec<Near<'a>>,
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
        Ok(Self(all))
    }

    fn entity(&self, at: u16) -> Option<&Entity> {
        self.0.get(usize::from(at)).filter(|n| n.class < ENTITIES)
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
        (0..self.0.len()).filter_map(|at| self.place(u16::try_from(at).ok()?))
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

    fn ties(&self, at: u16, middle: u16) -> impl Iterator<Item = Tie<u16, &'static str>> {
        let here = &self.0[usize::from(at)].ties;
        let ours = if at == middle { 1 } else { here.len() };
        here.iter().filter_map(move |(to, rel, theirs)| {
            let (says, back, share) = close(*rel)?;
            let crowd = (ours * self.0[usize::from(*to)].ties.len()) as f32;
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
            })
        });
        Some(Frame {
            middle,
            around: near.collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The graph that is in the repository, as it is served when there is no newer one.
    fn real() -> Graph {
        Graph::read(include_bytes!(
            "../../cockpit-server/assets/osint_scene.soa"
        ))
        .unwrap()
    }

    /// Entities with these classes, named by their address, and these ties.
    fn made(classes: &[u8], ties: &[(u16, u16, u8)]) -> Vec<u8> {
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
