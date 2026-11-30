import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { Miniflare } from "miniflare";

const root = fileURLToPath(new URL("../build/", import.meta.url));
const encoded = (text) => Buffer.from(text).toString("base64url");
const telegramUser = { id: 42, is_bot: false, first_name: "Owner" };
const telegramBot = { id: 99, is_bot: true, first_name: "Gmail" };

function telegramMessage(message_id, chat_id, text, from = telegramUser) {
  return {
    message_id,
    date: 1795000000,
    chat: { id: chat_id, type: "private" },
    from,
    text,
  };
}

function message(id, labelIds = ["INBOX", "UNREAD"]) {
  return {
    id,
    threadId: "thread1",
    labelIds,
    snippet: "Preview",
    payload: {
      mimeType: "multipart/mixed",
      headers: [
        { name: "From", value: "Alice <alice@example.org>" },
        { name: "Reply-To", value: "team@example.org" },
        { name: "Subject", value: "会议 <details>" },
        { name: "Date", value: "Thu, 1 Jan 2026 10:00:00 +0000" },
        { name: "Message-ID", value: "<original@example.org>" },
      ],
      parts: [
        {
          mimeType: "text/plain",
          body: { data: encoded("Please review the report. 欢迎参加。") },
        },
        {
          mimeType: "text/calendar",
          filename: "invite.ics",
          body: { attachmentId: "file1" },
        },
      ],
    },
  };
}

async function fixture(t, chatId = "42") {
  const messages = new Map(["a", "b", "c"].map((id) => [id, message(id)]));
  const telegram = [],
    sent = [],
    queries = [],
    histories = [],
    unexpected = [];
  const scenario = {
    history: "10",
    historyOnly: false,
    expired: false,
    failMarkRead: false,
    failSend: false,
    rejectTelegramSend: false,
    avatarCount: 0,
    rejectAvatarUpload: false,
  };
  const json = (value) => Response.json(value);
  const mf = new Miniflare({
    modules: true,
    modulesRoot: root,
    scriptPath: fileURLToPath(new URL("../build/index.js", import.meta.url)),
    modulesRules: [{ type: "CompiledWasm", include: ["**/*.wasm"] }],
    compatibilityDate: "2024-12-01",
    durableObjects: { MAILBOX: { className: "Mailbox", useSQLite: true } },
    kvNamespaces: ["EMAIL_BOT_KV"],
    bindings: {
      TELEGRAM_BOT_TOKEN: "fake",
      ...(chatId && { TELEGRAM_CHAT_ID: chatId }),
      TELEGRAM_WEBHOOK_SECRET: "fixture",
      TELEGRAM_WEBHOOK_URL: "https://mail.example.org/webhook",
      GMAIL_CLIENT_ID: "client",
      GMAIL_CLIENT_SECRET: "secret",
      GMAIL_REFRESH_TOKEN: "refresh",
    },
    outboundService: async (req) => {
      const url = new URL(req.url);
      if (
        url.hostname === "oauth2.googleapis.com" &&
        url.pathname === "/token"
      ) {
        const form = new URLSearchParams(await req.text());
        assert.equal(form.get("refresh_token"), "refresh");
        return json({ access_token: "access", expires_in: 3600 });
      }
      if (url.hostname === "api.telegram.org") {
        assert.equal(req.method, "POST");
        const method = url.pathname.split("/").pop();
        if (method === "setMyProfilePhoto") {
          const form = await req.formData();
          assert.deepEqual(JSON.parse(form.get("photo")), { type: "static", photo: "attach://avatar" });
          const file = form.get("avatar");
          assert.equal(file.type, "image/jpeg");
          assert.deepEqual(Buffer.from(await file.arrayBuffer()), await readFile(new URL("../src/bot-avatar.jpg", import.meta.url)));
          telegram.push({ method });
          if (scenario.rejectAvatarUpload) {
            return Response.json({ ok: false, error_code: 429 }, { status: 429 });
          }
          scenario.avatarCount++;
          return json({ ok: true, result: true });
        }
        assert.match(req.headers.get("content-type"), /application\/json/);
        const data = await req.json();
        telegram.push({ method, ...data });
        if (method === "getMe") return json({ ok: true, result: telegramBot });
        if (method === "getUserProfilePhotos") {
          assert.equal(data.user_id, telegramBot.id);
          return json({ ok: true, result: { total_count: scenario.avatarCount } });
        }
        if (method === "sendMessage" && scenario.rejectTelegramSend) {
          scenario.rejectTelegramSend = false;
          return Response.json(
            { ok: false, error_code: 429, description: "Too Many Requests" },
            { status: 429 },
          );
        }
        const result =
          method === "sendMessage" || method === "editMessageText"
            ? telegramMessage(
                data.message_id ?? telegram.length,
                data.chat_id,
                data.text,
                telegramBot,
              )
            : true;
        return json({ ok: true, result });
      }
      assert.equal(url.hostname, "gmail.googleapis.com");
      assert.equal(req.headers.get("Authorization"), "Bearer access");
      const path = url.pathname.replace("/gmail/v1/users/me/", "");
      if (path === "profile") return json({ historyId: scenario.history });
      if (path === "history") {
        histories.push(Object.fromEntries(url.searchParams));
        if (scenario.expired) return new Response(null, { status: 404 });
        if (
          scenario.historyOnly ||
          url.searchParams.get("startHistoryId") === scenario.history
        )
          return json({ historyId: scenario.history });
        if (url.searchParams.has("pageToken")) {
          return json({
            historyId: scenario.history,
            history: [{ id: "12", messagesAdded: [{ message: { id: "c" } }] }],
          });
        }
        return json({
          historyId: scenario.history,
          nextPageToken: "second",
          history: [{ id: "11", messagesAdded: [{ message: { id: "a" } }] }],
        });
      }
      if (path === "messages") {
        const q = Object.fromEntries(url.searchParams);
        queries.push(q);
        if (q.q.startsWith("in:inbox is:unread")) {
          return json({
            messages: [...messages.values()]
              .filter((m) => m.labelIds.includes("UNREAD"))
              .map((m) => ({ id: m.id })),
          });
        }
        return json(
          q.pageToken
            ? { messages: [{ id: "b" }] }
            : { messages: [{ id: "a" }], nextPageToken: "cursor +/=" },
        );
      }
      if (path === "messages/send") {
        const data = await req.json();
        sent.push({
          threadId: data.threadId,
          raw: Buffer.from(data.raw, "base64url").toString("utf8"),
        });
        if (scenario.failSend) return new Response(null, { status: 503 });
        return json({ id: "sent" });
      }
      const [, id, action] = path.split("/");
      const mail = messages.get(id);
      if (!mail) return new Response(null, { status: 404 });
      if (action === "attachments")
        return json({
          data: encoded(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Planning\r\nDTSTART:20261130T150000Z\r\nEND:VEVENT\r\nEND:VCALENDAR",
          ),
        });
      if (action === "trash") {
        mail.labelIds = ["TRASH"];
        return json(mail);
      }
      if (action === "modify") {
        const { addLabelIds = [], removeLabelIds = [] } = await req.json();
        if (scenario.failMarkRead && removeLabelIds.includes("UNREAD")) {
          scenario.failMarkRead = false;
          return new Response(null, { status: 503 });
        }
        mail.labelIds = [...new Set([...mail.labelIds, ...addLabelIds])].filter(
          (x) => !removeLabelIds.includes(x),
        );
        return json(mail);
      }
      if (path === "messages/" + id) return json(mail);
      unexpected.push(req.url);
      return new Response(null, { status: 500 });
    },
  });
  t.after(async () => {
    await mf.dispose();
    assert.deepEqual(unexpected, []);
  });
  let serial = 0;
  const post = (update, secret = "fixture") =>
    mf.dispatchFetch("https://test.invalid/webhook", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "X-Telegram-Bot-Api-Secret-Token": secret,
      },
      body: JSON.stringify(update),
    });
  const text = (value, chat = 42, id = ++serial) =>
    post({
      update_id: id,
      message: telegramMessage(id, chat, value),
    });
  const tap = (data) =>
    post({
      update_id: ++serial,
      callback_query: {
        id: String(serial),
        from: telegramUser,
        message: telegramMessage(100, 42, "Email actions", telegramBot),
        chat_instance: "fixture-chat",
        data,
      },
    });
  const tick = async () => {
    const worker = await mf.getWorker();
    return worker.scheduled({ cron: "*/2 * * * *" });
  };
  return {
    mf,
    messages,
    telegram,
    sent,
    queries,
    histories,
    scenario,
    post,
    text,
    tap,
    tick,
  };
}

test("webhook authentication, chat restriction and Gmail search pagination", async (t) => {
  const f = await fixture(t);
  assert.equal(
    await (await f.mf.dispatchFetch("https://test.invalid/health")).text(),
    "ok",
  );
  assert.equal(
    (await f.mf.dispatchFetch("https://test.invalid/poll")).status,
    404,
  );
  assert.equal((await f.post({ update_id: 111 }, "wrong")).status, 403);
  await f.text("/list5", 123);
  assert.equal(f.telegram.length, 0);
  await f.text("/start");
  assert.deepEqual(
    f.telegram.map((x) => x.method),
    ["setChatMenuButton", "setMyCommands", "sendMessage"],
  );
  assert.deepEqual(f.telegram[0].menu_button, { type: "commands" });
  assert.deepEqual(
    f.telegram[1].commands.map((c) => c.command),
    ["list5", "search", "cancel", "start", "id", "help"],
  );
  await f.text("/list5");
  assert.equal(f.queries.at(-1).maxResults, "5");
  await f.text("/search from:alice <预算>");
  const next =
    f.telegram.at(-1).reply_markup.inline_keyboard[0][0].callback_data;
  await f.tap(next);
  assert.deepEqual(f.queries.at(-1), {
    maxResults: "10",
    q: "from:alice <预算>",
    pageToken: "cursor +/=",
  });
  const prev =
    f.telegram.at(-1).reply_markup.inline_keyboard[0][0].callback_data;
  await f.tap(prev);
  assert.deepEqual(f.queries.at(-1), {
    maxResults: "10",
    q: "from:alice <预算>",
  });
  await f.text("/list5");
  await f.tap(next);
  assert.match(f.telegram.at(-1).text, /expired/);
});

test("setup authenticates before any changes and can recover without duplicating the avatar", async (t) => {
  const f = await fixture(t, null);
  const setup = (method, token) => f.mf.dispatchFetch("https://test.invalid/setup", {
    method, headers: token ? { Authorization: `Bearer ${token}` } : {},
  });
  assert.equal((await setup("GET", "fixture")).status, 405);
  assert.equal((await setup("POST")).status, 403);
  assert.equal((await setup("POST", "wrong")).status, 403);
  assert.deepEqual(f.telegram, []);

  f.scenario.rejectAvatarUpload = true;
  const partial = await setup("POST", "fixture");
  assert.equal(partial.status, 502);
  const failure = await partial.json();
  assert.equal(failure.ok, false);
  assert.equal(failure.webhook, "configured");
  assert.equal(failure.commands, "configured");
  assert.match(failure.avatar, /429/);
  assert.deepEqual(f.telegram.find(x => x.method === "setWebhook"), {
    method: "setWebhook", url: "https://mail.example.org/webhook", secret_token: "fixture",
    allowed_updates: ["message", "callback_query"],
  });
  assert.deepEqual(f.telegram.find(x => x.method === "setChatMenuButton"), {
    method: "setChatMenuButton", menu_button: { type: "commands" },
  });
  assert.ok(f.telegram.find(x => x.method === "setMyCommands").commands.some(c => c.command === "id"));

  f.scenario.rejectAvatarUpload = false;
  const responses = await Promise.all([setup("POST", "fixture"), setup("POST", "fixture")]);
  const avatars = [];
  for (const response of responses) {
    assert.equal(response.status, 200);
    const result = await response.json();
    assert.equal(result.ok, true);
    avatars.push(result.avatar);
  }
  assert.deepEqual(avatars.sort(), ["already_set", "uploaded"]);
  assert.equal(f.scenario.avatarCount, 1);
});

test("private /id works before binding, without exposing mailbox commands", async (t) => {
  const f = await fixture(t, null);
  const chat = 5_000_000_042;
  const update = { update_id: 1, message: telegramMessage(1, chat, "/id") };
  assert.equal((await f.post(update, "wrong")).status, 403);
  assert.deepEqual(await (await f.post(update)).json(), {
    method: "sendMessage", chat_id: chat, text: String(chat),
  });
  update.message.chat = { id: -123, type: "group" };
  assert.equal(await (await f.post(update)).text(), "ok");
  assert.equal(await (await f.text("/list5", chat)).text(), "ok");
  assert.deepEqual(f.queries, []);
  assert.deepEqual(f.telegram, []);
});

test("threaded replies, forwarding, labels, invite responses and deletion confirmation", async (t) => {
  const f = await fixture(t);
  await f.tap("show:a");
  assert.match(f.telegram.at(-1).text, /欢迎参加/);
  await f.tap("reply:a");
  await Promise.all([f.text("收到", 42, 1001), f.text("收到", 42, 1001)]);
  assert.equal(f.sent.length, 1);
  const [reply] = f.sent;
  assert.equal(reply.threadId, "thread1");
  assert.match(reply.raw, /To: team@example.org\r\n/);
  assert.match(reply.raw, /In-Reply-To: <original@example.org>/);
  assert.match(reply.raw, /References: <original@example.org>/);
  assert.equal(
    Buffer.from(reply.raw.split("\r\n\r\n")[1], "base64").toString(),
    "收到",
  );
  await f.tap("forward:a");
  await f.text("invalid");
  assert.match(f.telegram.at(-1).text, /Invalid recipient/);
  await f.text("forward@example.org");
  assert.equal(f.sent.length, 2);
  assert.match(f.sent[1].raw, /To: forward@example.org/);
  assert.equal(f.sent[1].threadId, undefined);
  await f.tap("cal_accept:a");
  await f.tap("cal_decline:a");
  assert.equal(f.sent.length, 4);
  await f.tap("star:a");
  await f.tap("important:a");
  assert.ok(f.messages.get("a").labelIds.includes("STARRED"));
  assert.ok(f.messages.get("a").labelIds.includes("IMPORTANT"));
  await f.tap("delete:a");
  await f.tap("confirm_delete:b");
  assert.ok(f.messages.get("b").labelIds.includes("INBOX"));
  await f.tap("cancel_delete:a");
  await f.tap("confirm_delete:a");
  assert.ok(f.messages.get("a").labelIds.includes("INBOX"));
  await f.tap("delete:a");
  await f.tap("confirm_delete:a");
  assert.deepEqual(f.messages.get("a").labelIds, ["TRASH"]);
});

test("Telegram text with an unmodeled formatting entity still reaches the command handler", async (t) => {
  const f = await fixture(t);
  await f.post({
    update_id: 80,
    message: {
      ...telegramMessage(123, 42, "/list5"),
      entities: [{ type: "expandable_blockquote", offset: 0, length: 6 }],
    },
  });
  assert.equal(f.queries[0].maxResults, "5");
});

test("a rejected Telegram notification leaves Gmail unread until redelivery succeeds", async (t) => {
  const f = await fixture(t);
  await f.tick();
  f.scenario.history = "12";
  f.scenario.rejectTelegramSend = true;
  await f.tick();
  assert.equal(f.telegram.length, 1);
  assert.ok(f.messages.get("a").labelIds.includes("UNREAD"));
  await f.tick();
  assert.deepEqual(f.telegram[1], f.telegram[0]);
  assert.ok(!f.messages.get("a").labelIds.includes("UNREAD"));
});

test("legacy KV prompt and ambiguous Gmail send are safe to retry", async (t) => {
  const f = await fixture(t);
  const kv = await f.mf.getKVNamespace("EMAIL_BOT_KV");
  await kv.put(
    "conv_42",
    JSON.stringify({
      action: "reply_body",
      msgId: "a",
      threadId: "thread1",
      to: "alice@example.org",
      subject: "test",
      timestamp: Date.now(),
    }),
  );
  f.scenario.failSend = true;
  await f.text("hello", 42, 60);
  await f.text("hello", 42, 60);
  assert.equal(f.sent.length, 1);
  assert.match(f.telegram.at(-1).text, /could not be confirmed/);
  await f.text("unrelated");
  assert.equal(f.sent.length, 1);
  await f.text("/cancel");
  await f.text("unrelated");
  assert.equal(f.sent.length, 1);
});

test("empty polls keep checking Gmail and only write when history advances", async (t) => {
  const f = await fixture(t);
  await f.tick(); // Create the initial SQLite checkpoint.
  const dir = f.mf.unsafeGetPersistPaths().get("do");
  const namespace = await f.mf.getDurableObjectNamespace("MAILBOX");
  const filename = namespace.idFromName("42").toString() + ".sqlite";
  const database = (await readdir(dir, { recursive: true })).find((path) =>
    path.endsWith(filename),
  );
  assert.ok(database, "mailbox database exists");
  const db = new DatabaseSync(join(dir, database), { readOnly: true });
  try {
    // A second connection's data_version changes on commits, even when
    // the writer replaces a row with the same value.
    const version = db.prepare("PRAGMA data_version");
    const baseline = version.get().data_version;
    await f.tick();
    await f.tick();
    assert.equal(version.get().data_version, baseline);

    f.scenario.historyOnly = true;
    f.scenario.history = "11";
    await f.tick();
    const advanced = version.get().data_version;
    assert.notEqual(advanced, baseline);
    await f.tick();
    assert.equal(version.get().data_version, advanced);
    assert.deepEqual(
      f.histories.map((q) => q.startHistoryId),
      ["10", "10", "10", "11"],
    );
    assert.equal(f.telegram.length, 0);
  } finally {
    db.close();
  }
});

test("scheduled baseline, paginated history and retry after mark-read failure", async (t) => {
  const f = await fixture(t);
  await f.tick();
  assert.equal(f.telegram.length, 0);
  f.scenario.history = "12";
  f.scenario.failMarkRead = true;
  await f.tick();
  assert.equal(f.telegram.length, 1);
  assert.match(f.telegram[0].text, /Planning/);
  await f.tick();
  assert.equal(f.telegram.length, 1);
  assert.ok(!f.messages.get("a").labelIds.includes("UNREAD"));
  await f.tick();
  assert.equal(f.histories.at(-1).pageToken, "second");
  assert.equal(f.telegram.length, 2);
  await f.tick();
  assert.equal(f.histories.at(-1).startHistoryId, "12");
  assert.equal(f.telegram.length, 2);
});

test("first empty poll checkpoints an imported KV cursor and its scan time", async (t) => {
  const f = await fixture(t);
  const kv = await f.mf.getKVNamespace("EMAIL_BOT_KV");
  await kv.put("gmail_history_id", "10");
  await f.tick();
  await kv.delete("gmail_history_id");
  f.scenario.expired = true;
  await f.tick();
  assert.deepEqual(
    f.histories.map((q) => q.startHistoryId),
    ["10", "10"],
  );
  assert.match(f.queries[0].q, /^in:inbox is:unread after:[1-9]\d*$/);
});

test("expired legacy history recovers unread mail and resumes at the snapshot", async (t) => {
  const f = await fixture(t);
  const kv = await f.mf.getKVNamespace("EMAIL_BOT_KV");
  await kv.put("gmail_history_id", "old");
  await kv.put("last_check_ts", "1795000000");
  f.scenario.expired = true;
  await f.tick();
  assert.equal(f.histories[0].startHistoryId, "old");
  assert.equal(f.queries[0].q, "in:inbox is:unread after:1794999999");
  assert.equal(f.telegram.length, 3);
  await f.tick();
  f.scenario.expired = false;
  await f.tick();
  assert.equal(f.histories.at(-1).startHistoryId, "10");
  assert.equal(f.telegram.length, 3);
});

test("expired legacy history without a timestamp leaves older unread mail alone", async (t) => {
  const f = await fixture(t);
  const kv = await f.mf.getKVNamespace("EMAIL_BOT_KV");
  await kv.put("gmail_history_id", "old");
  f.scenario.expired = true;
  await f.tick();
  assert.equal(f.queries.length, 0);
  assert.equal(f.telegram.length, 0);
  assert.ok(f.messages.get("a").labelIds.includes("UNREAD"));
  f.scenario.expired = false;
  await f.tick();
  assert.equal(f.histories.at(-1).startHistoryId, "10");
});
