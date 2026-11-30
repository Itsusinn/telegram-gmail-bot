<script>
  import { onMount, tick } from "svelte";
  import HtmlBody from "./HtmlBody.svelte";
  import { renderPlainText } from "./plain-text.js";

  const app = window.Telegram?.WebApp;
  const nativeBack = app?.isVersionAtLeast?.("6.1") && app.BackButton;
  let query = $state(""), search = $state("");
  let rows = $state.raw([]), nextPage = $state(null), listLoaded = false;
  let inReader = $state(false), mail = $state.raw(null);
  let status = $state(""), retry = $state(null), busy = $state(false);
  let subject = $state(), input = $state();
  let pending, listScroll = 0, lastButton;

  async function request(path, body, loading, apply, again) {
    pending?.abort();
    const controller = new AbortController();
    pending = controller;
    busy = true;
    status = loading;
    retry = null;
    try {
      const response = await fetch("/api/mail/" + path, {
        method: "POST", headers: { Authorization: "tma " + app.initData, "Content-Type": "application/json" },
        body: JSON.stringify(body), cache: "no-store", signal: controller.signal,
      });
      if (controller.signal.aborted) return;
      if (response.status === 403) { status = "Reopen the Mini App from the linked Telegram account."; return; }
      if (response.status === 404) { status = "This message is no longer available."; return; }
      if (!response.ok) throw new Error();
      const data = await response.json();
      if (!controller.signal.aborted) { status = ""; apply(data); }
    } catch {
      if (!controller.signal.aborted) {
        status = "Couldn’t load mail. Check your connection and try again.";
        retry = again;
      }
    } finally {
      if (!controller.signal.aborted) busy = false;
    }
  }

  function loadPage(page = null) {
    return request("list", { query: search, page }, "Loading messages…", data => {
      const byId = new Map(rows.map(row => [row.id, row]));
      for (const row of data.messages) byId.set(row.id, row);
      rows = [...byId.values()];
      nextPage = data.next;
      listLoaded = true;
      if (!rows.length && !nextPage) status = search ? "No messages match this search." : "Your inbox is empty.";
    }, () => loadPage(page));
  }

  function submitSearch(event) {
    event.preventDefault();
    search = query.trim();
    input.blur();
    rows = [];
    nextPage = null;
    listLoaded = false;
    loadPage();
  }

  function openMessage(id, button) {
    if (!inReader) { listScroll = window.scrollY; lastButton = button; }
    inReader = true;
    mail = null;
    if (nativeBack) nativeBack.show();
    window.scrollTo(0, 0);
    return request("open", { id, formatted: true }, "Opening message…", data => {
      mail = data;
      rows = rows.map(row => row.id === id ? { ...row, unread: false } : row);
      tick().then(() => subject?.focus({ preventScroll: true }));
    }, () => openMessage(id, button));
  }

  async function backToList() {
    pending?.abort();
    busy = false;
    status = "";
    retry = null;
    inReader = false;
    mail = null;
    if (nativeBack) nativeBack.hide();
    await tick();
    lastButton?.focus({ preventScroll: true });
    window.scrollTo(0, listScroll);
    if (!listLoaded) loadPage();
  }

  onMount(() => {
    if (nativeBack) nativeBack.onClick(backToList);
    app?.ready();
    app?.expand();
    if (!app?.initData) status = "Open Inbox from the private chat with your Telegram bot.";
    else {
      const id = new URLSearchParams(location.search).get("message");
      if (id) openMessage(id); else loadPage();
    }
    return () => { pending?.abort(); if (nativeBack) nativeBack.offClick(backToList); };
  });
</script>

<main>
  <section hidden={inReader} aria-labelledby="list-title">
    <header><img src="/logo.png" width="40" height="40" alt=""><h1 id="list-title">{search ? "Search results" : "Inbox"}</h1></header>
    {#if app?.initData}
      <form role="search" onsubmit={submitSearch}>
        <input type="search" bind:this={input} bind:value={query} aria-label="Search Gmail" placeholder="Search Gmail" maxlength="512" enterkeyhint="search">
        <button>Search</button>
      </form>
    {/if}
    <ul>
      {#each rows as row (row.id)}
        <li><button class="mail" class:unread={row.unread} aria-label={row.unread ? "Unread: " + row.sender + ", " + row.subject : undefined} onclick={e => openMessage(row.id, e.currentTarget)}>
          <span class="from">{row.sender}</span><span class="subject">{row.subject}</span><span class="snippet">{row.snippet}</span>
        </button></li>
      {/each}
    </ul>
    {#if nextPage && !busy && !retry}<button class="secondary" onclick={() => loadPage(nextPage)}>Load more</button>{/if}
  </section>
  {#if inReader}
    <section aria-label="Message">
      <button class="secondary" onclick={backToList}>‹ Back to list</button>
      {#if mail}
        <article>
          <h1 tabindex="-1" bind:this={subject}>{mail.subject}</h1>
          <div id="sender">{mail.sender}</div><div id="date">{mail.date}</div>
          <div id="body">
            {#each mail.parts ?? [{ text: mail.body }] as part}
              {#if part.html !== undefined}
                <HtmlBody html={part.html} images={mail.images} />
              {:else}
                <div use:renderPlainText={part.text}></div>
              {/if}
            {:else}
              This message has no text body.
            {/each}
          </div>
        </article>
      {/if}
    </section>
  {/if}
  <p role="status" id="status">{status}</p>
  {#if retry}<button class="secondary" onclick={retry}>Try again</button>{/if}
</main>
