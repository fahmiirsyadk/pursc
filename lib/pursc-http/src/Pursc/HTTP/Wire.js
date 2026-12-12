// Node's side of Pursc.HTTP.Wire's scalars (the native runtime's are in pursrt's wire.rs). Lengths and offsets
// count UTF-16 units.
export const putInt = (n) => (acc) => acc + n + ",";
export const putNumber = (x) => (acc) => acc + (Object.is(x, -0) ? "-0" : x) + ",";
export const putString = (t) => (acc) => acc + t.length + ":" + t;

const token = (s, i, end) => {
  const j = s.indexOf(end, i);
  return i < 0 || j < 0 ? null : s.slice(i, j);
};

export const getIntImpl = (got) => (bad) => (s) => (i) => {
  const t = token(s, i, ",");
  const n = t !== null && /^-?\d{1,10}$/.test(t) ? Number(t) : NaN;
  return (n | 0) === n ? got(n)(i + t.length + 1) : bad("expected an integer");
};

export const getNumberImpl = (got) => (bad) => (s) => (i) => {
  const t = token(s, i, ",");
  return t !== null && /^(-?(\d+(\.\d+)?(e[+-]\d+)?|Infinity)|NaN)$/.test(t) ? got(Number(t))(i + t.length + 1) : bad("expected a number");
};

export const getStringImpl = (got) => (bad) => (s) => (i) => {
  const t = token(s, i, ":");
  if (t === null || !/^\d{1,10}$/.test(t)) return bad("expected a string");
  const from = i + t.length + 1, to = from + Number(t);
  return to <= s.length ? got(s.slice(from, to))(to) : bad("expected a string");
};
