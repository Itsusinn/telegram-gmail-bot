function mailLink(raw, caption) {
  let url;
  try { url = new URL(raw); } catch { return null; }
  if (!["https:", "http:"].includes(url.protocol) || url.username || url.password) return null;

  const link = document.createElement("a");
  link.href = raw;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  link.title = raw;
  if (caption) {
    link.textContent = caption;
    const host = document.createElement("small");
    host.textContent = url.host;
    link.append(" ", host);
  } else {
    link.textContent = raw.length > 64 ? url.host + " ↗" : raw;
  }
  return link;
}

function appendLinkedText(parent, text) {
  // Plain-text mail commonly writes a destination as <https://...>.
  const urls = /<(https?:\/\/[^\s<>]+)>|https?:\/\/[^\s<>"，。！？；、]+/gi;
  let offset = 0;
  for (const match of text.matchAll(urls)) {
    let raw = match[1] || match[0].replace(/[.,;:!?]+$/, "");
    if (!match[1] && raw.endsWith(")") && !raw.includes("(")) raw = raw.slice(0, -1);
    const link = mailLink(raw);
    if (!link) continue;
    parent.append(text.slice(offset, match.index), link);
    offset = match.index + (match[1] ? match[0].length : raw.length);
  }
  parent.append(text.slice(offset));
}

export function renderPlainText(node, body) {
  const fragment = document.createDocumentFragment();
  const text = (body || "").replace(/\r\n?/g, "\n");
  for (const block of text.split(/\n[ \t\u00a0]*\n(?:[ \t\u00a0]*\n)*/)) {
    if (!block.trim()) continue;
    const p = document.createElement("p");
    // A short action label and its bracketed URL form a single link.
    const action = /^([^\n<>]{1,64}?)[ \t]*(?:\n[ \t]*)?<((?:https?):\/\/[^\s<>]+)>[ \t]*$/i.exec(block);
    const link = action && mailLink(action[2], action[1].trim());
    if (link) p.append(link);
    else appendLinkedText(p, block);
    fragment.append(p);
  }
  node.replaceChildren(fragment.childNodes.length ? fragment : "This message has no text body.");
}
