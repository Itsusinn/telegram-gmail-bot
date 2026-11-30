# Telegram Gmail Bot — Cloudflare Workers Setup

## 1. Create a Telegram Bot via @BotFather

1. Open Telegram and search for **@BotFather**
2. Send `/newbot`
3. Choose a name (e.g. `Gmail Bot`)
4. Choose a username ending in `bot` (e.g. `my_gmail_bot`)
5. Copy the **bot token** (e.g. `123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11`)

## 2. Get Gmail OAuth Credentials from Google Cloud Console

1. Go to [Google Cloud Console](https://console.cloud.google.com/)
2. Create a new project (e.g. `telegram-gmail-bot`)
3. Go to **APIs & Services → Library**
4. Enable **Gmail API**
5. Go to **APIs & Services → Credentials**
6. Click **Create Credentials** → **OAuth client ID**
7. If prompted, configure the **OAuth consent screen** first:
   - Choose **External**
   - Fill in app name and your email
   - Add scopes: `gmail.modify`
   - Add your Google account as a test user
8. Create the OAuth client:
   - Application type: **Web application**
   - Name: `telegram-gmail-bot`
   - Authorized redirect URIs: add `https://developers.google.com/oauthplayground`
9. Copy the **Client ID** and **Client Secret**

## 3. Get Gmail Refresh Token via OAuth Playground

1. Go to [OAuth Playground](https://developers.google.com/oauthplayground/)
2. Click the gear icon (⚙️) in the top right
3. Check **Use your own OAuth credentials**
4. Enter your **Client ID** and **Client Secret**
5. In the left panel, find and select these scopes:
   - `https://www.googleapis.com/auth/gmail.modify`
6. Click **Authorize APIs**
7. Sign in with your Google account and grant permission
8. Click **Exchange authorization code for tokens**
9. Copy the **Refresh token** (the long string under "Refresh token")

> **Important:** Save the refresh token immediately — it's only shown once.

## 4. Install Wrangler CLI and Login

```bash
# Install dependencies and the Rust/Wasm build tools from the repository root
npm ci
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.8.1 --locked

# Login to Cloudflare
npx wrangler login
```

## 5. Create KV Namespace

For an upgrade, keep the existing namespace binding. On a new account, create your own namespace and replace the ID in `wrangler.toml`. Wrangler creates the `Mailbox` Durable Object through the included migration.

```bash
# Create the KV namespace
npx wrangler kv namespace create EMAIL_BOT_KV
```

This outputs something like:
```
{ binding = "EMAIL_BOT_KV", id = "abc123..." }
```

Copy the `id` value and paste it into `wrangler.toml`:
```toml
[[kv_namespaces]]
binding = "EMAIL_BOT_KV"
id = "abc123..."
```

## 6. Set All Secrets via Wrangler

```bash
npx wrangler secret put TELEGRAM_BOT_TOKEN
# Paste your bot token from BotFather

npx wrangler secret put TELEGRAM_WEBHOOK_SECRET
# Choose a random token of 1–256 characters from A-Z, a-z, 0-9, _ and -.
# Use the same value when registering the Telegram webhook.

npx wrangler secret put TELEGRAM_CHAT_ID
# Set this after your bot replies to /id in a private chat.

npx wrangler secret put GMAIL_CLIENT_ID
# Paste your Google OAuth client ID

npx wrangler secret put GMAIL_CLIENT_SECRET
# Paste your Google OAuth client secret

npx wrangler secret put GMAIL_REFRESH_TOKEN
# Paste your Gmail refresh token
```

### How to get your Telegram Chat ID

Once the Worker is deployed and its Telegram webhook is registered, open a private chat with your bot and send `/id`. The bot replies with the number to store in `TELEGRAM_CHAT_ID`. You can do this before configuring Gmail.

## 7. Deploy the Worker

```bash
npx wrangler deploy
```

This deploys to: `https://telegram-gmail-bot.<your-subdomain>.workers.dev`

## 8. Set up Telegram

Before deploying, set `TELEGRAM_WEBHOOK_URL` in the `[vars]` section of `wrangler.toml` to the public HTTPS URL of your Worker's `/webhook` endpoint. After deployment, call `POST /setup` using the secret stored in `TELEGRAM_WEBHOOK_SECRET`. You can do this before configuring Gmail or binding a private chat.

```bash
curl --fail-with-body -X POST "https://{WORKER_HOST}/setup" \
  -H "Authorization: Bearer ${TELEGRAM_WEBHOOK_SECRET}"
```


The Worker registers the webhook, publishes the slash commands and configures the Inbox menu button for the linked private chat, and uploads the project logo if the bot has no profile photo. It keeps pending Telegram updates. The JSON response reports each step. If a Telegram request fails, the endpoint returns HTTP 502 and you can retry. An existing avatar is reported as `already_set`.

When upgrading from TypeScript, set `TELEGRAM_WEBHOOK_SECRET` and register the webhook again. Existing Gmail OAuth secrets and the Telegram bot token can be reused.

After upgrading, repeat the authenticated setup request or send /start in the linked private chat to refresh its menu. The Mini App runs at /app on the webhook domain. Its mailbox API checks Telegram’s signature, the configured owner ID, and a one-hour launch lifetime. Reopen the Mini App to renew access. Notifications and search results leave mail unread. Opening the full text in the Mini App or choosing Show in chat marks that message as read.

The first scheduled run on a fresh deployment records a baseline. The Worker checks Gmail every two minutes. An empty poll with an unchanged history cursor makes no SQLite writes. If Gmail expires a history cursor, the Worker checks unread inbox mail since the scan that produced its last saved checkpoint. For a legacy cursor with no recorded timestamp, it starts a fresh baseline to preserve older unread mail.

## 9. Test the Bot

`npm run build` builds the Svelte Mini App with Vite alongside the Rust Worker. The reader prefers the HTML alternative and displays its tables, styles, links and embedded images in a sandboxed document. Remote assets stay blocked. Run `npm run test:reader` with Chrome installed to exercise the production frontend on a mobile-sized viewport.

1. Open your bot in Telegram
2. Send `/start`
3. Send `/list5` to see your last 5 emails
4. Tap buttons to reply, forward, star, or delete

## Troubleshooting

| Issue | Fix |
|-------|-----|
| Bot doesn't respond | Check webhook is set: `curl https://api.telegram.org/bot{TOKEN}/getWebhookInfo` |
| Webhook URL changed | Update `TELEGRAM_WEBHOOK_URL`, deploy and call `POST /setup` again. |
| Cron not firing | Check `wrangler tail` for logs, verify cron schedule in wrangler.toml |
| Gmail auth errors | Re-generate refresh token via OAuth Playground |
| KV errors | Verify KV namespace ID matches in wrangler.toml |

## Architecture

```
Telegram → Cloudflare Worker (/webhook)
                ├── Parse update
                ├── Route to handler
                ├── Call Gmail API (OAuth2 refresh)
                ├── Update mailbox Durable Object state
                └── Reply to Telegram

Cron (*/2 * * * *) → Cloudflare Worker (scheduled)
                ├── Fetch unread from Gmail
                ├── Resume the stored Gmail history cursor
                └── Send previews to Telegram

Open full message in chat or Mini App → Mark as read in Gmail
```
