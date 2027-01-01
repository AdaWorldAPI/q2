// What both views of the OSINT graph that go from place to place have in common (OsintFrame, OsintRomanesco).
export interface Place {
  address: number;
  label: string;
  class: number;
  ties: number;
}

// As in OsintGraph.
export const CLASS = [
  { name: 'System', color: '#4dd0e1' },
  { name: 'Stakeholder', color: '#ffb547' },
  { name: 'Person', color: '#35d07f' },
  { name: 'Civic system', color: '#9b8cff' },
  { name: 'Historical system', color: '#ff637d' },
];
export const colour = (c: number) => CLASS[c]?.color ?? '#8899aa';
export const short = (text: string, most: number) => (text.length > most ? `${text.slice(0, most - 1).trimEnd()}…` : text);
export const many = (n: number, one: string, more: string) => `${n} ${n === 1 ? one : more}`;
export const field = { background: '#111a28', color: '#d9e9f9', border: '1px solid #2a4a6a', borderRadius: 6, padding: '8px 10px', fontSize: 15 } as const;
