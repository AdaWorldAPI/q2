// The OSINT graph from one place in it: an entity in the middle and around it, on a Poincaré disk, what has to do with
// it — near and large what is close, small and at the rim what is far. A tap on one makes it the middle. What is where,
// and how much of it, the server decides (crates/osint-frame); this only draws it.
import { useEffect, useState } from 'react';
import { Link, useSearchParams } from 'react-router-dom';

interface Place {
  address: number;
  label: string;
  class: number;
  ties: number;
}
interface Near extends Place {
  tie: string;
  through: number;
  r: number;
  turn: number;
  ring: 0 | 1 | 2;
}
interface Frame extends Place {
  around: Near[];
}

// As in OsintGraph.
const CLASS = [
  { name: 'System', color: '#4dd0e1' },
  { name: 'Stakeholder', color: '#ffb547' },
  { name: 'Person', color: '#35d07f' },
  { name: 'Civic system', color: '#9b8cff' },
  { name: 'Historical system', color: '#ff637d' },
];
const colour = (c: number) => CLASS[c]?.color ?? '#8899aa';

/** Of each ring: the radius of a dot, the size of its name, and how much of the name fits. */
const SIZE = [
  { dot: 9, font: 15, most: 26 },
  { dot: 6, font: 11.5, most: 20 },
  { dot: 3.5, font: 9, most: 14 },
];
const R = 300;
/** On a phone the disk is half as wide, so what is written on it has to be twice as large, and there is less of it. */
const PHONE = '(max-width: 640px)';
const size = (ring: number, large: number) => ({ dot: SIZE[ring].dot * large, font: SIZE[ring].font * large, most: Math.round(SIZE[ring].most / Math.sqrt(large)) });

function useLarge() {
  const [phone, setPhone] = useState(() => matchMedia(PHONE).matches);
  useEffect(() => {
    const query = matchMedia(PHONE);
    const now = () => setPhone(query.matches);
    query.addEventListener('change', now);
    return () => query.removeEventListener('change', now);
  }, []);
  return phone ? 1.7 : 1;
}

const short = (text: string, most: number) => (text.length > most ? `${text.slice(0, most - 1).trimEnd()}…` : text);

interface Spot extends Near {
  x: number;
  y: number;
}

/**
 * Where each thing is drawn. The direction comes from its address and the distance from the walk; names that would lie
 * on each other are moved apart along their circle, the nearer things first, so that those stay where they always are.
 */
export function spots(around: Near[], large: number): Spot[] {
  const done: Spot[] = [];
  const half = (n: Near) => Math.min(n.label.length, size(n.ring, large).most) * size(n.ring, large).font * 0.28 + 4;
  const clash = (a: Spot, b: Spot) =>
    Math.abs(a.x - b.x) < half(a) + half(b) && Math.abs(a.y - b.y) < size(a.ring, large).font + size(b.ring, large).font + 2;
  // The name in the middle has its room as well.
  const inMiddle = (s: Spot) => Math.abs(s.x) < half(s) + 70 * large && Math.abs(s.y) < 34 * large;
  for (const n of around) {
    const put = (turn: number, r: number) => ({ ...n, x: R * r * Math.cos(turn * 2 * Math.PI), y: R * r * Math.sin(turn * 2 * Math.PI) });
    // On a phone nothing is at the rim, so what there is may spread.
    const r = Math.min(0.92, n.r * (large > 1 ? 1.25 : 1));
    let best: Spot | null = null;
    // First around the circle, then a little further out.
    for (const out of [r, r * 1.12, r * 1.25]) {
      for (let step = 0; step < 60 && !best && out < 0.97; step += 1) {
        const spot = put(n.turn + ((step % 2 ? 1 : -1) * Math.ceil(step / 2)) / 60, out);
        if (!inMiddle(spot) && !done.some((d) => clash(spot, d))) best = spot;
      }
    }
    done.push(best ?? put(n.turn, r));
  }
  return done;
}

function Disk({ frame, go }: { frame: Frame; go: (at: number) => void }) {
  const large = useLarge();
  // The rim is the first thing a small picture can do without.
  const all = spots(large > 1 ? frame.around.filter((n) => n.ring < 2) : frame.around, large);
  const at = new Map<number, { x: number; y: number }>([[frame.address, { x: 0, y: 0 }], ...all.map((s) => [s.address, s] as const)]);
  const close = new Set([frame.address]);
  return (
    <svg viewBox={large > 1 ? '-320 -310 640 640' : '-380 -330 760 660'} role="group" aria-label={`Around ${frame.label}`} style={{ width: '100%', maxHeight: '76vh', display: 'block' }}>
      <circle r={R} fill="#0d1420" stroke="#1e2b3d" />
      {all.map((s) => {
        const from = at.get(s.through)!;
        return <line key={s.address} x1={from.x} y1={from.y} x2={s.x} y2={s.y} stroke={colour(s.class)} strokeOpacity={close.has(s.through) ? 0.45 : 0.18} strokeWidth={2 - s.ring * 0.6} />;
      })}
      {all.map((s) => {
        const { dot, font, most } = size(s.ring, large);
        const through = s.through === frame.address ? frame.label : all.find((t) => t.address === s.through)?.label;
        const text = `${through} ${s.tie} ${s.label}`;
        return (
          <g
            key={s.address}
            transform={`translate(${s.x} ${s.y})`}
            role="button"
            tabIndex={0}
            aria-label={s.label}
            style={{ cursor: 'pointer' }}
            onClick={() => go(s.address)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                go(s.address);
              }
            }}
          >
            <title>{text}</title>
            <circle r={18 * large} fill="transparent" />
            <circle r={dot} fill="#0a0e17" stroke={colour(s.class)} strokeWidth={2} />
            <text y={dot + font} textAnchor="middle" fontSize={font} fill="#d9e9f9" fillOpacity={1 - s.ring * 0.2}>
              {short(s.label, most)}
            </text>
          </g>
        );
      })}
      <circle r={15 * large} fill={colour(frame.class)} />
      <text y={36 * large} textAnchor="middle" fontSize={19 * large} fontWeight={600} fill="#fff">{short(frame.label, large > 1 ? 18 : 34)}</text>
    </svg>
  );
}

/** What is known of the one in the middle: the card that the other view shows as well. */
function Card({ label }: { label: string }) {
  const [html, setHtml] = useState('');
  useEffect(() => {
    const over = new AbortController();
    setHtml('');
    fetch(`/api/osint/card.html?name=${encodeURIComponent(label)}&fragment=1`, { signal: over.signal })
      .then((r) => (r.ok ? r.text() : ''))
      .then(setHtml)
      .catch(() => {});
    return () => over.abort();
  }, [label]);
  // Our own server's template, which escapes what it shows; OsintGraph takes it the same way.
  return html ? <div className="osint-frame-card" dangerouslySetInnerHTML={{ __html: html }} /> : null;
}

const field = { background: '#111a28', color: '#d9e9f9', border: '1px solid #2a4a6a', borderRadius: 6, padding: '8px 10px', fontSize: 15 } as const;

function Search({ go }: { go: (at: number) => void }) {
  const [text, setText] = useState('');
  // What was found, and for what: nothing of an earlier question is offered under a new one.
  const [answer, setAnswer] = useState<{ to: string; found: Place[] }>({ to: '', found: [] });
  const found = text.trim() && answer.to === text ? answer.found : [];
  useEffect(() => {
    if (!text.trim()) return;
    const over = new AbortController();
    const soon = setTimeout(() => {
      fetch(`/api/osint/frame?find=${encodeURIComponent(text)}`, { signal: over.signal })
        .then((r) => (r.ok ? r.json() : []))
        .then((found: Place[]) => setAnswer({ to: text, found }))
        .catch(() => {});
    }, 150);
    return () => {
      clearTimeout(soon);
      over.abort();
    };
  }, [text]);
  const to = (at: number) => {
    setText('');
    go(at);
  };
  return (
    <form
      role="search"
      style={{ position: 'relative', flex: '1 1 14rem', maxWidth: '24rem' }}
      onSubmit={(e) => {
        e.preventDefault();
        if (found[0]) to(found[0].address);
      }}
    >
      <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Find somebody or something" aria-label="Find somebody or something" style={{ ...field, width: '100%', boxSizing: 'border-box' }} />
      {found.length > 0 && (
        <ul style={{ ...field, position: 'absolute', zIndex: 5, left: 0, right: 0, margin: '4px 0 0', padding: 4, listStyle: 'none', maxHeight: '50vh', overflow: 'auto' }}>
          {found.map((p) => (
            <li key={p.address}>
              <button type="button" onClick={() => to(p.address)} style={{ all: 'unset', cursor: 'pointer', display: 'block', width: '100%', padding: '6px 8px', boxSizing: 'border-box' }}>
                <span style={{ color: colour(p.class) }}>●</span> {p.label}
              </button>
            </li>
          ))}
        </ul>
      )}
    </form>
  );
}

export function OsintFrame() {
  const [params, setParams] = useSearchParams();
  const at = params.get('at');
  const [frame, setFrame] = useState<Frame | null>(null);
  const [wrong, setWrong] = useState('');
  const [tries, setTries] = useState(0);
  useEffect(() => {
    const over = new AbortController();
    fetch(`/api/osint/frame${at === null ? '' : `?at=${encodeURIComponent(at)}`}`, { signal: over.signal })
      .then(async (r) => {
        if (!r.ok) throw new Error(r.status === 404 || r.status === 400 ? 'There is nothing at that address.' : 'The graph does not answer.');
        setFrame(await r.json());
        setWrong('');
      })
      .catch((e: Error) => {
        if (!over.signal.aborted) setWrong(e.message);
      });
    return () => over.abort();
  }, [at, tries]);
  // Every step is an address of its own, so the browser's back goes back.
  const go = (to: number) => setParams({ at: String(to) });
  const names = new Map(frame ? [[frame.address, frame.label] as const, ...frame.around.map((n) => [n.address, n.label] as const)] : []);
  return (
    <main style={{ minHeight: '100vh', background: '#0a0e17', color: '#d9e9f9', fontFamily: 'Inter, ui-sans-serif, system-ui, sans-serif', padding: 12, boxSizing: 'border-box' }}>
      <header style={{ display: 'flex', flexWrap: 'wrap', gap: 12, alignItems: 'center' }}>
        <Search go={go} />
        <span style={{ fontSize: 13, display: 'flex', flexWrap: 'wrap', gap: 10 }}>
          {CLASS.map((c) => <span key={c.name}><span style={{ color: c.color }}>●</span> {c.name}</span>)}
        </span>
        <Link to="/osint" style={{ color: '#8fc7ff', marginLeft: 'auto', fontSize: 14 }}>All of it</Link>
      </header>
      {wrong && <p role="alert">{wrong} <Link to="/osint-frame" onClick={() => setTries(tries + 1)} style={{ color: '#8fc7ff' }}>To the beginning</Link></p>}
      {frame && !wrong && (
        <>
          <Disk frame={frame} go={go} />
          {frame.around.length === 0 && <p>Nothing in the graph is tied to {frame.label}.</p>}
          <section style={{ display: 'flex', flexWrap: 'wrap', gap: 24, fontSize: 14 }}>
            <div style={{ flex: '1 1 18rem' }}>
              <h1 style={{ fontSize: 20, margin: '8px 0' }}>{frame.label}</h1>
              <p style={{ color: '#93a9bf', margin: '0 0 8px' }}>{CLASS[frame.class]?.name}, {frame.ties} {frame.ties === 1 ? 'tie' : 'ties'}</p>
              <Card label={frame.label} />
            </div>
            <ul style={{ flex: '1 1 18rem', listStyle: 'none', padding: 0, margin: '8px 0' }}>
              {frame.around.map((n) => (
                <li key={n.address} style={{ padding: '3px 0', opacity: 1 - n.ring * 0.18 }}>
                  <span style={{ color: '#93a9bf' }}>{names.get(n.through)} {n.tie}</span>{' '}
                  <button type="button" onClick={() => go(n.address)} style={{ all: 'unset', cursor: 'pointer', color: '#8fc7ff' }}>{n.label}</button>
                </li>
              ))}
            </ul>
          </section>
        </>
      )}
    </main>
  );
}
