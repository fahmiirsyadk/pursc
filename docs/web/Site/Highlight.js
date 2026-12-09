const esc = (s) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

const span = (cls, text) => `<span class="${cls}">${esc(text)}</span>`;

const scan = (code, re, renderMatch) => {
  let out = "";
  let last = 0;
  for (const m of code.matchAll(re)) {
    if (m.index > last) out += esc(code.slice(last, m.index));
    out += renderMatch(m);
    last = m.index + m[0].length;
  }
  if (last < code.length) out += esc(code.slice(last));
  return out;
};

const PS_RE =
  /(\{-[\s\S]*?-\}|--(?![!#$%&*+./<=>?@\\^|~:-])[^\n]*)|("""[\s\S]*?"""|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])')|\b(module|where|import|as|hiding|data|newtype|type|class|instance|derive|foreign|infix|infixl|infixr|forall|let|in|do|ado|case|of|if|then|else|true|false)\b(?![ \t]*:(?!:))|\b([a-z_][A-Za-z0-9_']*)\b|\b([A-Z][A-Za-z0-9_']*(?:\.[A-Z][A-Za-z0-9_']*)*)\b|\b(0x[0-9a-fA-F_]+|\d+(?:\.\d+)?)\b|(->|<-|=>|<=|::|<\/>|<\$>|<\*>|<<<|>>>|=<<|>>=|<>|==|\/=|&&|\|\||\\|[=|$:])/g;

const highlightPureScript = (code) =>
  scan(code, PS_RE, (m) => {
    if (m[1]) return span("hl-com", m[1]);
    if (m[2]) return span("hl-str", m[2]);
    if (m[3]) return span("hl-kw", m[3]);
    if (m[4]) return esc(m[4]);
    if (m[5]) return span("hl-type", m[5]);
    if (m[6]) return span("hl-num", m[6]);
    if (m[7]) return span("hl-op", m[7]);
    return esc(m[0]);
  });

const SH_RE =
  /(^|\n)(\$ )|(?:(^|\s)(#[^\n]*))|("(?:\\.|[^"\\])*"|'[^']*')|\b([A-Z_][A-Z0-9_]*)(?==)|(?:(^|\s)(--?[a-zA-Z0-9][-a-zA-Z0-9_]*))|(&&|\|\||\|)|\b(pursc|npm|curl|sh|cd|ls|scp|ssh|git|node|esbuild|tailwindcss|purs-backend-es|grep)\b/g;

const highlightShell = (code) =>
  scan(code, SH_RE, (m) => {
    if (m[2]) return `${m[1]}${span("hl-prompt", "$")} `;
    if (m[4]) return `${esc(m[3])}${span("hl-com", m[4])}`;
    if (m[5]) return span("hl-str", m[5]);
    if (m[6]) return span("hl-type", m[6]);
    if (m[8]) return `${esc(m[7])}${span("hl-attr", m[8])}`;
    if (m[9]) return span("hl-op", m[9]);
    if (m[10]) return span("hl-fn", m[10]);
    return esc(m[0]);
  });

const YAML_RE =
  /(?:(^|\s)(#[^\n]*))|("(?:\\.|[^"\\])*"|'[^']*')|(?:(^|\n)([ \t]*(?:-[ \t]+)?)([A-Za-z0-9_.-]+)(:))|(?:(^|[ \t\[,])(true|false|\d+(?:\.\d+)?)(?=[ \t\],\n]|$))/g;

const highlightYaml = (code) =>
  scan(code, YAML_RE, (m) => {
    if (m[2]) return `${esc(m[1])}${span("hl-com", m[2])}`;
    if (m[3]) return span("hl-str", m[3]);
    if (m[6]) return `${m[4]}${esc(m[5])}${span("hl-attr", m[6])}${span("hl-op", m[7])}`;
    if (m[9]) return `${esc(m[8])}${span("hl-num", m[9])}`;
    return esc(m[0]);
  });

const C_RE =
  /(\/\*[\s\S]*?\*\/|\/\/[^\n]*)|(#\s*[a-zA-Z_]\w*)|(<[A-Za-z0-9_./-]+\.h>)|("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])')|\b(return|if|else|for|while|struct|typedef|const|static|void|unsigned|int|char|extern)\b|\b(uint64_t|uint32_t|int64_t|int32_t|size_t|bool)\b|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([a-zA-Z_]\w*)(?=\s*\()/g;

const highlightC = (code) =>
  scan(code, C_RE, (m) => {
    if (m[1]) return span("hl-com", m[1]);
    if (m[2]) return span("hl-kw", m[2]);
    if (m[3]) return span("hl-str", m[3]);
    if (m[4]) return span("hl-str", m[4]);
    if (m[5]) return span("hl-kw", m[5]);
    if (m[6]) return span("hl-type", m[6]);
    if (m[7]) return span("hl-num", m[7]);
    if (m[8]) return span("hl-fn", m[8]);
    return esc(m[0]);
  });

export const highlight = (lang) => (code) => {
  const key = (lang || "").trim().toLowerCase();
  if (key === "purescript" || key === "purs") return highlightPureScript(code);
  if (key === "bash" || key === "sh" || key === "shell") return highlightShell(code);
  if (key === "yaml" || key === "yml") return highlightYaml(code);
  if (key === "c") return highlightC(code);
  return esc(code);
};
