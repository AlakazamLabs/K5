//! The scenes the page shows, from what [`super::gather`] found. Every number,
//! percentage, minimum and day is worked out here; the page only writes the
//! sentences. A scene below its minimum has no numbers at all.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{Datelike, NaiveDate, Timelike};
use serde_json::{json, Map, Value};

use super::gather::{Decision, Found, Work};
use super::Span;

/// The least each scene needs to be shown.
mod least {
    /// Messages the person wrote.
    pub const YOU: usize = 5;
    /// Agents met, and the months they were met in.
    pub const GROWTH: (usize, usize) = (2, 2);
    /// Messages between their agents.
    pub const TALK: i64 = 20;
    /// Questions answered.
    pub const ASKED: usize = 5;
    /// Requests, and the days they were on.
    pub const NIGHT: (i64, usize) = (50, 5);
    /// Apps and pages online, together.
    pub const SHIPPED: i64 = 1;
    /// Agents at work at once.
    pub const TOGETHER: usize = 3;
}

/// Agents in the answer.
const AGENTS_MAX: usize = 60;
const RING_MAX: usize = 12;
const LINKS_MAX: usize = 24;
/// After hours: from this hour, and before that one.
const EVENING: u32 = 18;
const MORNING: u32 = 8;

fn state(some: bool) -> Value {
    json!({ "state": if some { "thin" } else { "none" } })
}

fn withheld() -> Value {
    json!({ "state": "withheld" })
}

/// The one entry with the highest count; None for a tie or nothing.
fn only_top<K: Clone>(counts: impl IntoIterator<Item = (K, i64)>) -> Option<(K, i64)> {
    let mut top: Option<(K, i64)> = None;
    let mut tie = false;
    for (k, n) in counts {
        match &top {
            Some((_, best)) if n < *best => {}
            Some((_, best)) if n == *best => tie = true,
            _ => (top, tie) = (Some((k, n)), false),
        }
    }
    top.filter(|(_, n)| !tie && *n > 0)
}

struct View<'a> {
    found: &'a Found,
    span: &'a Span,
    /// Ids that a scene names, so they must be among the agents.
    named: BTreeSet<String>,
}

impl View<'_> {
    /// The day of the first row a number was counted from. Every row is from
    /// the person's own beginning on, so this says nothing about anybody else.
    fn since(&self, first: Option<i64>) -> NaiveDate {
        self.span.day(first.unwrap_or(self.span.from).max(self.span.from))
    }

    fn name(&mut self, id: &str) -> String {
        self.named.insert(id.to_string());
        id.to_string()
    }

    fn you(&mut self) -> Value {
        let wrote: Vec<&(i64, Option<String>)> = self.found.messages.iter().filter(|(at, _)| self.span.has(*at)).collect();
        if wrote.len() < least::YOU {
            return state(!wrote.is_empty());
        }
        let mut to: HashMap<&str, i64> = HashMap::new();
        let mut hours = [0i64; 24];
        let mut days = BTreeSet::new();
        for (at, agent) in &wrote {
            let t = self.span.local(*at);
            hours[t.hour() as usize] += 1;
            days.insert(t.date_naive());
            if let Some(id) = agent {
                *to.entry(id).or_default() += 1;
            }
        }
        days.extend(self.found.answers.iter().filter(|a| self.span.has(a.at)).map(|a| self.span.day(a.at)));
        let first = wrote.iter().map(|(at, _)| *at).min().unwrap_or(self.span.from);
        let top = only_top(to).map(|(id, n)| json!({ "id": self.name(id), "messages": n }));
        json!({
            "state": "ok", "since": self.since(Some(first)), "messages": wrote.len(),
            "first": self.span.day(first), "top": top, "days": days.len(), "hours": hours,
        })
    }

    /// When they first wrote to, or answered, each of their agents.
    fn met(&self) -> HashMap<&str, i64> {
        let mut met: HashMap<&str, i64> = HashMap::new();
        let wrote = self.found.messages.iter().filter_map(|(at, to)| Some((to.as_deref()?, *at)));
        let answered = self.found.answers.iter().filter_map(|a| Some((a.project.as_deref()?, a.at)));
        for (id, at) in wrote.chain(answered).filter(|(id, _)| self.found.cast.contains(*id)) {
            met.entry(id).and_modify(|f| *f = (*f).min(at)).or_insert(at);
        }
        met
    }

    fn growth(&self, shown: &HashSet<&str>) -> Value {
        let met = self.met();
        let before = met.values().filter(|at| **at < self.span.from).count();
        let mut months: BTreeMap<u32, Vec<(i64, &str)>> = BTreeMap::new();
        for (id, at) in met.iter().filter(|(_, at)| self.span.has(**at)) {
            months.entry(self.span.local(*at).month()).or_default().push((*at, id));
        }
        let added: usize = months.values().map(Vec::len).sum();
        if added < least::GROWTH.0 || months.len() < least::GROWTH.1 {
            return state(added > 0);
        }
        let first = met.values().copied().min().unwrap_or(self.span.from);
        let mut total = before;
        let rows: Vec<Value> = (1..=12)
            .map(|m| {
                let mut new = months.remove(&m).unwrap_or_default();
                new.sort_unstable();
                total += new.len();
                let ids: Vec<&str> = new.iter().map(|(_, id)| *id).filter(|id| shown.contains(id)).collect();
                json!({ "month": m, "added": new.len(), "total": total, "ids": ids })
            })
            .collect();
        json!({
            "state": "ok", "since": self.since(Some(first)), "before": before, "added": added, "months": rows,
            // They were here before lines named their writer: who they met
            // until then isn't known.
            "partial": !self.found.named_from_start && first > self.span.from,
        })
    }

    fn talk(&mut self) -> Value {
        if !self.found.admin {
            return withheld();
        }
        let Some(talk) = &self.found.talk else { return state(false) };
        let pairs = &talk.pairs;
        let total: i64 = pairs.values().sum();
        if total < least::TALK {
            return state(total > 0);
        }
        let mut each: HashMap<&str, i64> = HashMap::new();
        for ((a, b), n) in pairs {
            *each.entry(a).or_default() += n;
            *each.entry(b).or_default() += n;
        }
        let busiest = only_top(pairs.iter().map(|((a, b), n)| ((a.as_str(), b.as_str()), *n)));
        // The busiest pair is always in the ring.
        let in_pair = |id: &str| busiest.is_some_and(|((a, b), _)| a == id || b == id);
        let mut ring: Vec<&str> = each.keys().copied().collect();
        ring.sort_by_key(|id| (!in_pair(id), Reverse(each[id]), *id));
        ring.truncate(RING_MAX);
        ring.sort_by_key(|id| (Reverse(each[id]), *id));
        let mut links: Vec<(&str, &str, i64)> = pairs
            .iter()
            .map(|((a, b), n)| (a.as_str(), b.as_str(), *n))
            .filter(|(a, b, _)| ring.contains(a) && ring.contains(b))
            .collect();
        links.sort_by_key(|(a, b, n)| (Reverse(*n), *a, *b));
        links.truncate(LINKS_MAX);
        let link = |(a, b, n): (&str, &str, i64)| json!({ "a": a, "b": b, "count": n });
        let out = json!({
            "state": "ok", "since": self.since(talk.since), "total": total,
            "ring": ring,
            "links": links.into_iter().map(link).collect::<Vec<_>>(),
            "busiest": busiest.map(|((a, b), n)| link((a, b, n))),
        });
        let ring: Vec<String> = ring.into_iter().map(str::to_string).collect();
        self.named.extend(ring);
        out
    }

    fn asked(&self, shown: &HashSet<&str>) -> Value {
        if self.found.decisions_unread {
            return state(false);
        }
        let done: Vec<_> = self.found.answers.iter().filter(|a| self.span.has(a.at)).collect();
        if done.len() < least::ASKED {
            return state(!done.is_empty());
        }
        let of = |d: Decision| done.iter().filter(|a| a.decision == d).count();
        let mut waits: Vec<i64> = done.iter().map(|a| (a.at - a.asked_at).max(0)).collect();
        waits.sort_unstable();
        let mid = waits.len() / 2;
        let median = if waits.len() % 2 == 1 { waits[mid] } else { (waits[mid - 1] + waits[mid]) / 2 };
        let by: BTreeSet<&str> = done.iter().filter_map(|a| a.project.as_deref()).filter(|id| shown.contains(id)).collect();
        let mut out = json!({
            "state": "ok", "since": self.since(done.iter().map(|a| a.at).min()), "total": done.len(),
            "approved": of(Decision::Approved), "declined": of(Decision::Declined), "answered": of(Decision::Answered),
            "medianSeconds": median, "agents": by,
        });
        if self.found.answers_left_out {
            out["withoutComputer"] = true.into();
        }
        out
    }

    fn night(&mut self, work: &Work) -> Value {
        let mut hours = [0i64; 24];
        let mut days = BTreeSet::new();
        let mut late: HashMap<&str, i64> = HashMap::new();
        for (id, slots) in &work.slots {
            for (slot, n) in slots {
                let t = self.span.local(slot / 1000);
                hours[t.hour() as usize] += n;
                days.insert(t.date_naive());
                if after_hours(t.hour()) {
                    *late.entry(id.as_str()).or_default() += n;
                }
            }
        }
        let total: i64 = hours.iter().sum();
        if total < least::NIGHT.0 || days.len() < least::NIGHT.1 {
            return state(total > 0);
        }
        let evening: i64 = (0..24u32).filter(|h| after_hours(*h)).map(|h| hours[h as usize]).sum();
        let busiest = only_top(late).map(|(id, _)| self.name(id));
        json!({
            "state": "ok", "since": self.since(work.since),
            "percent": (evening * 200 + total) / (total * 2), "from": EVENING, "to": MORNING,
            "hours": hours, "busiest": busiest,
        })
    }

    fn shipped(&self) -> Value {
        let Some(shipped) = &self.found.shipped else { return state(false) };
        if shipped.apps + shipped.pages < least::SHIPPED {
            return state(shipped.releases > 0);
        }
        json!({
            "state": "ok", "since": self.since(shipped.since),
            "apps": shipped.apps, "releases": shipped.releases, "pages": shipped.pages,
        })
    }

    /// The five minutes with most of their agents at work; the latest of equals.
    fn together(&mut self, work: &Work) -> Option<(i64, Vec<String>)> {
        let mut at: BTreeMap<i64, Vec<&String>> = BTreeMap::new();
        for (id, slots) in &work.slots {
            for slot in slots.keys() {
                at.entry(*slot).or_default().push(id);
            }
        }
        let (slot, ids) = at.into_iter().max_by_key(|(slot, ids)| (ids.len(), *slot))?;
        let mut ids: Vec<String> = ids.into_iter().cloned().collect();
        ids.sort_unstable();
        if ids.len() >= least::TOGETHER {
            self.named.extend(ids.iter().cloned());
        }
        Some((slot, ids))
    }

    /// Their agents: the ones they wrote to most first, everyone a scene names
    /// among them.
    fn agents(&self) -> Vec<String> {
        let mut to: HashMap<&str, i64> = HashMap::new();
        for id in self.found.messages.iter().filter(|(at, _)| self.span.has(*at)).filter_map(|(_, to)| to.as_deref()) {
            *to.entry(id).or_default() += 1;
        }
        let mut ids: Vec<&String> = self.found.cast.iter().collect();
        let rank = |id: &String| (Reverse(to.get(id.as_str()).copied().unwrap_or(0)), id.clone());
        ids.sort_by_key(|id| (!self.named.contains(*id), rank(id)));
        ids.truncate(AGENTS_MAX);
        ids.sort_by_key(|id| rank(id));
        ids.into_iter().cloned().collect()
    }
}

fn after_hours(hour: u32) -> bool {
    !(MORNING..EVENING).contains(&hour)
}

/// The answer when nobody can say whose the owner token is: no numbers.
pub(super) fn not_linked(span: &Span, now: i64) -> Value {
    json!({
        "schema": 1, "year": span.year, "tz": span.tz.name(), "asOf": now * 1000, "who": super::who::NOT_LINKED,
        "empty": true, "agentCount": 0, "agents": [], "scenes": {},
    })
}

pub(super) fn build(found: &Found, span: &Span, now: i64) -> Value {
    let mut v = View { found, span, named: BTreeSet::new() };
    let mut scenes = Map::new();
    scenes.insert("you".into(), v.you());
    scenes.insert("talk".into(), v.talk());
    scenes.insert("shipped".into(), v.shipped());
    let (night, peak) = match &found.work {
        Some(work) => (v.night(work), v.together(work)),
        None if found.admin => (state(false), None),
        None => (withheld(), None),
    };
    scenes.insert("night".into(), night);

    let ids = v.agents();
    let shown: HashSet<&str> = ids.iter().map(String::as_str).collect();
    scenes.insert("growth".into(), v.growth(&shown));
    scenes.insert("asked".into(), v.asked(&shown));
    let together = match peak {
        _ if !found.admin => withheld(),
        None => state(false),
        Some((_, at_work)) if at_work.len() < least::TOGETHER => state(true),
        Some((slot, at_work)) => {
            let t = span.local(slot / 1000);
            let at_work: HashSet<&str> = at_work.iter().map(String::as_str).collect();
            let (working, resting): (Vec<&String>, Vec<&String>) = ids.iter().partition(|id| at_work.contains(id.as_str()));
            json!({
                "state": "ok", "since": v.since(found.work.as_ref().and_then(|w| w.since)), "peak": at_work.len(),
                "day": t.date_naive(), "time": t.format("%H:%M").to_string(), "working": working, "resting": resting,
            })
        }
    };
    scenes.insert("together".into(), together);

    let empty = found.cast.is_empty() || !scenes.values().any(|s| s["state"] == "ok");
    let agents: Vec<Value> = ids
        .iter()
        .filter_map(|id| Some((id, found.agents.get(id)?)))
        .map(|(id, a)| {
            // A name only for an agent they can reach today.
            let name = (!a.retired).then(|| crate::workspace::display::agent_display_name_with_name(&a.path, &a.name));
            json!({ "id": id, "name": name, "retired": a.retired })
        })
        .collect();
    json!({
        "schema": 1, "year": span.year, "tz": span.tz.name(), "asOf": now * 1000, "who": "you",
        "computer": found.computer, "empty": empty,
        "agentCount": found.cast.len(), "agents": agents, "scenes": scenes,
    })
}
