<script>
  import { onDestroy } from "svelte";
  import { populateEmail } from "./html-email.js";

  let { html, images } = $props();
  let frame;
  let observer;

  // Only this fixed shell goes through srcdoc. Its policy is active before any mail is inserted.
  const shell = `<!doctype html><html><head><meta charset="utf-8">
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">
    <meta name="referrer" content="no-referrer">
    <style>html{color-scheme:light;background:white;color:#202124}
    body{margin:0;font:16px/1.45 system-ui,sans-serif;overflow-wrap:anywhere}
    img,table{max-width:100%}img{object-fit:contain}</style>
    </head><body></body></html>`;

  function loaded() {
    const doc = frame.contentDocument;
    if (!doc?.head.querySelector('meta[http-equiv]')) return;
    populateEmail(doc, html, images ?? {});
    doc.addEventListener("click", event => {
      const link = event.target.closest?.("a[href]");
      if (!link) return;
      event.preventDefault();
      if (!event.isTrusted) return;
      if (link.getAttribute("href").startsWith("#")) {
        doc.getElementById(link.hash.slice(1))?.scrollIntoView();
      } else if (window.Telegram?.WebApp?.isVersionAtLeast?.("6.1")) {
        window.Telegram.WebApp.openLink(link.href);
      } else {
        window.open(link.href, "_blank", "noopener,noreferrer");
      }
    });
    const resize = () => {
      if (frame?.isConnected) frame.style.height = Math.min(16000, Math.max(40, doc.body.scrollHeight, doc.body.getBoundingClientRect().bottom) + 8) + "px";
    };
    observer?.disconnect();
    observer = new ResizeObserver(resize);
    observer.observe(doc.body);
    resize();
  }

  onDestroy(() => observer?.disconnect());
</script>

<iframe title="Original email" bind:this={frame} srcdoc={shell} sandbox="allow-same-origin" referrerpolicy="no-referrer" onload={loaded}></iframe>

<style>
  iframe { display: block; width: 100%; height: 40px; border: 0; background: white; }
</style>
