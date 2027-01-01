// The whole OSINT graph as a romanesco: a head of families, each a head of smaller families, down to the single entity.
// A tap on a part goes into it and there is a whole head again; a tap on an entity goes to it in its frame (OsintFrame).
// What belongs together and where it stands the server decides (crates/osint-frame); this only draws it.
import { memo, useEffect, useMemo, useRef, useState } from 'react';
import { Link, useNavigate, useSearchParams } from 'react-router-dom';
import { CLASS, colour, field, many, short } from './osintPlaces';
import type { Place } from './osintPlaces';

/** An entity, or a family with parts of its own, in the unit disk of what it is a part of. */
export interface Bud extends Place {
  size: number;
  x: number;
  y: number;
  r: number;
  parts?: Bud[];
}

let asked: Promise<Bud | null> | undefined;
/** The romanesco, asked for once as long as the page is open. */
export function useRomanesco(): Bud | null | undefined {
  const [bud, setBud] = useState<Bud | null>();
  useEffect(() => {
    let here = true;
    asked ??= fetch('/api/osint/romanesco').then((r) => (r.ok ? r.json() : null)).catch(() => null);
    void asked.then((b) => {
      if (!b) asked = undefined;
      if (here) setBud(b);
    });
    return () => {
      here = false;
    };
  }, []);
  return bud;
}

/** A bud and where it stands in the whole picture; `way` leads to it, part by part. */
export interface Stands {
  bud: Bud;
  x: number;
  y: number;
  r: number;
  way: number[];
}
export const whole = (bud: Bud): Stands => ({ bud, x: 0, y: 0, r: 1, way: [] });
const partsOf = ({ bud, x, y, r, way }: Stands): Stands[] => (bud.parts ?? []).map((p, k) => ({ bud: p, x: x + r * p.x, y: y + r * p.y, r: r * p.r, way: [...way, k] }));

/** As far along this way as there are heads. */
export function follow(all: Bud, way: number[]): Stands[] {
  const been = [whole(all)];
  for (const k of way) {
    const next = partsOf(been[been.length - 1])[k];
    if (!next?.bud.parts) break;
    been.push(next);
  }
  return been;
}

/** The way to the head that this entity stands in. */
export function wayTo(bud: Bud, address: number): number[] | null {
  for (const [k, p] of (bud.parts ?? []).entries()) {
    if (!p.parts) {
      if (p.address === address) return [];
    } else {
      const way = wayTo(p, address);
      if (way) return [k, ...way];
    }
  }
  return null;
}

/** The head of the family that is named after this entity, for a small picture of it. */
export const familyOf = (all: Bud | null | undefined, address: number) => all?.parts?.find((p) => p.parts && p.address === address);

/** How much smaller each bud on a floret is than the one outside of it: what a family stands on is finer than an entity,
 * so that nobody takes its buds for families. */
const FINE = 0.011;
const COARSE = 0.034;
const GOLDEN = Math.PI * (3 - Math.sqrt(5));

/**
 * One floret, drawn: buds in the golden angle that grow with their distance from the tip, and each of them is such a
 * floret again. `colours` are those of the foot, the side and the tip.
 */
function floret(size: number, [foot, side, tip]: readonly string[], less: number, deep = 1): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = size;
  const c = canvas.getContext('2d');
  if (!c) return canvas;
  const half = size / 2;
  const disk = (x: number, y: number, r: number, fill: string | CanvasGradient) => {
    c.fillStyle = fill;
    c.beginPath();
    c.arc(x, y, r, 0, 2 * Math.PI);
    c.fill();
  };
  disk(half, half, half * 0.97, foot);
  const bud = deep > 0 ? floret(Math.max(24, size * 0.25), [foot, side, tip], COARSE, deep - 1) : null;
  // The outer ones first: towards the tip each lies over those outside of it.
  for (let k = 0; k * less < 3.6; k += 1) {
    const out = half * (1 - Math.sqrt(2 * less) * 0.75) * Math.exp(-less * k);
    const r = out * Math.sqrt(2 * less) * 0.98;
    const turn = k * GOLDEN;
    const [x, y] = [half + out * Math.cos(turn), half + out * Math.sin(turn)];
    const light = c.createRadialGradient(x - r * 0.3, y - r * 0.35, r * 0.05, x, y, r);
    light.addColorStop(0, tip);
    light.addColorStop(0.5, side);
    light.addColorStop(1, foot);
    disk(x, y, r, light);
    if (bud && r > 3) {
      // Each leans outwards, as its tip does.
      c.save();
      c.globalAlpha = 0.75;
      c.translate(x, y);
      c.rotate(turn);
      c.drawImage(bud, -r, -r, 2 * r, 2 * r);
      c.restore();
    }
  }
  // All of it is a cone: light from above on the left, dark at the foot on the other side.
  const all = c.createRadialGradient(half * 0.72, half * 0.66, half * 0.1, half, half, half);
  all.addColorStop(0, 'rgba(255, 255, 235, 0.28)');
  all.addColorStop(0.45, 'rgba(0, 0, 0, 0)');
  all.addColorStop(1, 'rgba(0, 10, 4, 0.5)');
  disk(half, half, half * 0.97, all);
  return canvas;
}

/** Families are as green as a romanesco, and deeper in a little lighter; entities have the colour of their class. */
const GREEN = [
  ['#1d3312', '#557d2c', '#93b84e'],
  ['#2a481a', '#76a33c', '#bddb73'],
  ['#365a21', '#90bd4c', '#dcf39f'],
];
const LEAF = [
  ['#14606c', '#4dd0e1', '#e0fbff'],
  ['#7a4d0c', '#ffb547', '#fff0cc'],
  ['#146b38', '#35d07f', '#d6ffe7'],
  ['#4536a0', '#9b8cff', '#f0edff'],
  ['#8d2438', '#ff637d', '#ffe3e8'],
];
let drawn: string[][] | undefined;

/** The florets that [`Buds`] is made of. */
export function Florets() {
  drawn ??= [GREEN.map((c) => floret(640, c, FINE).toDataURL()), LEAF.map((c) => floret(256, c, COARSE).toDataURL())];
  return (
    <defs>
      {drawn.map((all, kind) => all.map((href, k) => <image key={`${kind}-${k}`} id={`floret-${kind}-${k}`} href={href} x={-1.03} y={-1.03} width={2.06} height={2.06} />))}
    </defs>
  );
}

/** A bud with all that is in it, in the unit disk. It never changes, so going into it only moves it. */
export const Buds = memo(function Buds({ bud, depth = 0, least = 0, r = 1 }: { bud: Bud; depth?: number; least?: number; r?: number }) {
  return (
    <>
      <use href={bud.parts ? `#floret-0-${Math.min(depth, 2)}` : `#floret-1-${bud.class}`} />
      {r > least && bud.parts?.map((p, k) => ({ p, k })).reverse().map(({ p, k }) => (
        <g key={k} transform={`translate(${p.x} ${p.y}) scale(${p.r})`}>
          <Buds bud={p} depth={depth + 1} least={least} r={r * p.r} />
        </g>
      ))}
    </>
  );
});

const SIDE = 640;
const HALF = SIDE / 2;

function Head({ all, here, go }: { all: Bud; here: Stands; go: (to: Stands) => void }) {
  const svg = useRef<SVGSVGElement>(null);
  const [width, setWidth] = useState(SIDE);
  useEffect(() => {
    const see = new ResizeObserver(([e]) => setWidth(Math.min(e.contentRect.width, e.contentRect.height) || SIDE));
    if (svg.current) see.observe(svg.current);
    return () => see.disconnect();
  }, []);
  const scale = (HALF * 0.97) / here.r;
  const parts = partsOf(here);
  // Names are written at their size on the screen, whatever the picture is scaled to, and where there is room for them.
  const font = (13 * SIDE) / width;
  const names = parts
    .map((p) => {
      const r = p.r * scale;
      return { ...p, sx: (p.x - here.x) * scale, sy: (p.y - here.y) * scale, sr: r, most: Math.floor((r * 2.1) / (font * 0.56)) };
    })
    .filter((p) => p.most >= Math.min(5, p.bud.label.length) && p.sr > font * 0.9)
    .reverse();
  // The larger ones first; what would lie on another is left out, and is in the list below.
  const wide = (p: (typeof names)[number]) => (Math.min(p.most, p.bud.label.length) * font * 0.58) / 2 + font * 0.2;
  const clear = names.filter((p, k) => !names.slice(0, k).some((q) => Math.abs(p.sx - q.sx) < wide(p) + wide(q) && Math.abs(p.sy - q.sy) < font * 1.3));
  return (
    <svg ref={svg} viewBox={`${-HALF} ${-HALF} ${SIDE} ${SIDE}`} role="group" aria-label={here.way.length ? `The family of ${here.bud.label}` : 'All families'} className="romanesco">
      <Florets />
      <g className="romanesco-all" style={{ transform: `scale(${scale}) translate(${-here.x}px, ${-here.y}px)` }}>
        <Buds bud={all} />
        {/* Its neighbours lie over it a little, as long as one is not in it. */}
        {here.way.length > 0 && <g transform={`translate(${here.x} ${here.y}) scale(${here.r})`}><Buds bud={here.bud} depth={here.way.length} /></g>}
      </g>
      {/* What is around the head one is in steps back. */}
      <path d={`M${-SIDE * 2} ${-SIDE * 2}H${SIDE * 2}V${SIDE * 2}H${-SIDE * 2}ZM${HALF * 0.97} 0A${HALF * 0.97} ${HALF * 0.97} 0 1 0 ${-HALF * 0.97} 0A${HALF * 0.97} ${HALF * 0.97} 0 1 0 ${HALF * 0.97} 0Z`} fillRule="evenodd" fill="#0a0e17" />
      {/* As they are drawn: where two overlap, the one in front is the one meant. */}
      {parts.slice().reverse().map((p) => (
        // The list below is the same for the keyboard and for who hears the page.
        <circle key={p.way.join('.')} className="romanesco-part" aria-hidden="true" cx={(p.x - here.x) * scale} cy={(p.y - here.y) * scale} r={p.r * scale} onClick={() => go(p)}>
          <title>{p.bud.parts ? `The family of ${p.bud.label}: ${p.bud.size}` : p.bud.label}</title>
        </circle>
      ))}
      <g key={here.way.join('.')} className="romanesco-names" aria-hidden="true">
        {clear.map((p) => (
          <text key={p.way.join('.')} x={p.sx} y={p.sy + font * 0.35} textAnchor="middle" fontSize={font} strokeWidth={font * 0.28}>{short(p.bud.label, Math.max(4, p.most))}</text>
        ))}
      </g>
    </svg>
  );
}

export function OsintRomanesco() {
  const all = useRomanesco();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const [into, of] = [params.get('in'), params.get('of')];
  const been = useMemo(() => {
    if (!all) return [];
    const way = into !== null ? into.split('.').map(Number) : of !== null ? wayTo(all, Number(of)) ?? [] : [];
    return follow(all, way);
  }, [all, into, of]);
  const here = been[been.length - 1];
  const to = (way: number[]) => navigate(way.length ? `/osint-romanesco?in=${way.join('.')}` : '/osint-romanesco');
  const go = (s: Stands) => (s.bud.parts ? to(s.way) : navigate(`/osint-frame?at=${s.bud.address}`));
  const button = { ...field, cursor: 'pointer', fontSize: 14, padding: '6px 10px' } as const;
  return (
    <main className="osint-romanesco">
      <style>{STYLE}</style>
      <header>
        <nav aria-label="Where this is">
          {been.map((s, k) => (
            <span key={k}>
              {k > 0 && <span aria-hidden="true"> › </span>}
              {k === been.length - 1 ? <strong aria-current="page">{k ? `${s.bud.label} (${s.bud.size})` : 'All families'}</strong> : <button type="button" onClick={() => to(s.way)}>{k ? `${s.bud.label} (${s.bud.size})` : 'All families'}</button>}
            </span>
          ))}
        </nav>
        <span className="classes">{CLASS.map((c) => <span key={c.name}><span style={{ color: c.color }}>●</span> {c.name}</span>)}</span>
        <Link to="/osint-frame">From one place</Link>
      </header>
      {all === null && <p role="alert">The graph does not answer. Please load the page again.</p>}
      {all && here && (
        <>
          <Head all={all} here={here} go={go} />
          <p>{here.way.length ? <>The family of <Link to={`/osint-frame?at=${here.bud.address}`}>{here.bud.label}</Link>: </> : 'All who are tied to somebody: '}{many(here.bud.size, 'entity', 'entities')}</p>
          <ul>
            {partsOf(here).reverse().map((p) => (
              <li key={p.way.join('.')}>
                <button type="button" onClick={() => go(p)} style={{ ...button, borderColor: p.bud.parts ? '#86ad45' : colour(p.bud.class) }}>{p.bud.label}{p.bud.parts && ` (${p.bud.size})`}</button>
              </li>
            ))}
          </ul>
        </>
      )}
    </main>
  );
}

const STYLE = `
.osint-romanesco { min-height: 100vh; background: #0a0e17; color: #d9e9f9; font-family: Inter, ui-sans-serif, system-ui, sans-serif; font-size: 14px; padding: 12px; box-sizing: border-box; }
.osint-romanesco a { color: #8fc7ff; }
.osint-romanesco header { display: flex; flex-wrap: wrap; gap: 8px 16px; align-items: center; }
.osint-romanesco header nav { font-size: 16px; }
.osint-romanesco header nav button { all: unset; cursor: pointer; color: #8fc7ff; }
.osint-romanesco header nav button:focus-visible { outline: 2px solid #8fc7ff; outline-offset: 2px; }
.osint-romanesco header > a { margin-left: auto; }
.osint-romanesco .classes { display: flex; flex-wrap: wrap; gap: 10px; font-size: 13px; }
.osint-romanesco ul { list-style: none; display: flex; flex-wrap: wrap; gap: 8px; padding: 0; }
.romanesco { display: block; width: 100%; height: min(78vh, 100vw); margin: 8px 0; }
.romanesco-all { transition: transform 700ms cubic-bezier(.3, 0, .2, 1); }
.romanesco-part { fill: transparent; cursor: pointer; }
.romanesco-part:hover { fill: #fff; fill-opacity: .12; }
.romanesco-names { pointer-events: none; animation: romanesco-names 300ms 500ms backwards; }
.romanesco-names text { fill: #fff; font-weight: 600; paint-order: stroke; stroke: #0b140c; stroke-linejoin: round; }
@keyframes romanesco-names { from { opacity: 0; } }
@media (prefers-reduced-motion: reduce) { .romanesco-all { transition: none; } .romanesco-names { animation: none; } }
`;
