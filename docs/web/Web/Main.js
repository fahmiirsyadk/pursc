export const copyText = (text) => () => navigator.clipboard?.writeText(text);
export const currentPath = () => {
  const base = new URL(document.baseURI).pathname;
  return location.pathname.startsWith(base) ? location.pathname.slice(base.length) : location.pathname;
};
