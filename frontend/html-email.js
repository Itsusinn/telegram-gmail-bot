// Rebuild ordinary email markup from an inert template document. Sender scripts,
// browsing contexts, forms, and resource-loading attributes never enter the live document.
const tags = new Set(("a abbr address article aside b bdi bdo big blockquote br button caption center cite code col colgroup dd del details div dl dt em figcaption figure font footer h1 h2 h3 h4 h5 h6 header hr i img ins kbd li main mark ol p pre q s samp section small span strike strong sub summary sup table tbody td tfoot th thead time tr tt u ul wbr").split(" "));
const skip = new Set("script noscript template iframe object embed link meta base title textarea select input audio video".split(" "));
const attributes = new Set("align alt bgcolor border cellpadding cellspacing class color colspan dir face height id lang role rowspan size start style title valign width".split(" "));
const raster = /^data:image\/(?:png|jpeg|gif|webp);base64,[a-z0-9+/=\s]+$/i;

function copyAttributes(source, target) {
  for (const attr of source.attributes) {
    if (attributes.has(attr.name)) target.setAttribute(attr.name, attr.value);
  }
}

function destination(raw) {
  if (raw?.startsWith("#")) return raw;
  try {
    const url = new URL(raw);
    if (["http:", "https:"].includes(url.protocol) && !url.username && !url.password) return url.href;
  } catch { /* Relative addresses have no trustworthy base in an email. */ }
  return null;
}

export function populateEmail(doc, html, images) {
  const inert = doc.createElement("template").content.ownerDocument;
  const root = inert.createElement("html");
  root.innerHTML = html;

  function append(source, parent) {
    if (source.nodeType === Node.TEXT_NODE) {
      parent.append(source.data);
      return;
    }
    if (source.nodeType !== Node.ELEMENT_NODE || source.namespaceURI !== "http://www.w3.org/1999/xhtml") return;
    const tag = source.localName;
    if (tag === "style") {
      const style = doc.createElement("style");
      style.media = source.media;
      style.textContent = source.textContent;
      doc.head.append(style);
      return;
    }
    if (skip.has(tag) || source.hidden) return;
    let target = parent;
    if (tags.has(tag)) {
      target = doc.createElement(tag);
      copyAttributes(source, target);
      if (tag === "a") {
        const href = destination(source.getAttribute("href"));
        if (href) {
          target.setAttribute("href", href);
          target.target = "_blank";
          target.rel = "noopener noreferrer";
        }
      } else if (tag === "img") {
        let src = source.getAttribute("src") ?? "";
        if (/^cid:/i.test(src)) {
          try {
            const cid = decodeURIComponent(src.slice(4));
            src = Object.hasOwn(images, cid) ? images[cid] : "";
          } catch { src = ""; }
        }
        if (raster.test(src)) target.src = src;
      }
      parent.append(target);
    }
    for (const child of source.childNodes) append(child, target);
  }

  for (const style of root.querySelectorAll("head > style")) append(style, doc.head);
  const body = root.querySelector("body") ?? root;
  copyAttributes(body, doc.body);
  for (const child of body.childNodes) append(child, doc.body);
  const responsive = doc.createElement("style");
  responsive.textContent = `html,body{height:auto!important;min-height:0!important}
    @media(max-width:640px){body,table,td,div,img{box-sizing:border-box;min-width:0!important;max-width:100%!important}img{height:auto!important}}`;
  doc.head.append(responsive);
}
