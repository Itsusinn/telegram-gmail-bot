# Telegram Gmail Bot — Cloudflare Workers

A Telegram bot that lets you manage your Gmail directly from Telegram. Written in Rust and compiled to WebAssembly for Cloudflare Workers.

[English](#english) | [فارسی](#فارسی)

---

<a id="english"></a>
## English

### Features

- List your latest emails with inline action buttons
- Search emails using Gmail search syntax
- Reply, forward, star, mark important, or delete emails
- Send an acceptance or decline email for calendar invitations
- Automatic notifications for new unread emails (every 2 minutes)
- Open Inbox from the private chat menu to search Gmail and read full messages. New mail stays unread until you open it in the Mini App or select Show in chat.
- Paginated email listing

### Commands

| Command | Description |
|---------|-------------|
| `/start` or `/help` | Show welcome message and available commands |
| `/id` | Show this private chat’s numeric ID, including before mailbox setup |
| `/list5` | Show last 5 emails |
| `/search <query>` | Search emails (Gmail syntax) |
| `/cancel` | Cancel current action |

**Search examples:**
```
/search from:amazon
/search subject:invoice
/search is:unread
/search has:attachment
/search newer_than:7d
/search label:work
```

### How to Get API Keys

#### 1. Telegram Bot Token (via @BotFather)

1. Open Telegram and search for **@BotFather**
2. Send `/newbot`
3. Choose a display name (e.g. `Gmail Bot`)
4. Choose a username ending in `bot` (e.g. `my_gmail_bot`)
5. Copy the **bot token** (e.g. `123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11`)

#### 2. Telegram chat ID

After deploying the Worker and registering its webhook, send `/id` in a private chat with your bot. Use the number it replies with as `TELEGRAM_CHAT_ID`. This command also works before the mailbox is configured.

#### 3. Gmail OAuth Credentials (Google Cloud Console)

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

#### 4. Gmail Refresh Token (OAuth Playground)

1. Go to [OAuth Playground](https://developers.google.com/oauthplayground/)
2. Click the gear icon (⚙️) in the top right
3. Check **Use your own OAuth credentials**
4. Enter your **Client ID** and **Client Secret**
5. Select these scopes:
   - `https://www.googleapis.com/auth/gmail.modify`
6. Click **Authorize APIs**
7. Sign in with your Google account and grant permission
8. Click **Exchange authorization code for tokens**
9. Copy the **Refresh token**

> **Important:** Save the refresh token immediately — it's only shown once.

### Deployment

The Worker uses one SQLite-backed Durable Object per configured chat. The first poll imports the existing `gmail_history_id` from `EMAIL_BOT_KV` or starts at the current Gmail history ID. Pending reply, forward and delete prompts retain their ten-minute lifetime. Run `/list5` or `/search` to refresh pagination after upgrading.

Run `npm test` after installing the build tools to exercise the compiled Worker locally. See [SETUP.md](SETUP.md) for the webhook secret and upgrade steps.

#### Prerequisites

- Node.js 22.13+ and a current stable Rust toolchain
- A Cloudflare account

#### Steps

1. **Install Wrangler CLI**
   ```bash
   npm ci
   ```

2. **Login to Cloudflare**
   ```bash
   npx wrangler login
   ```

3. **Install Rust build tools**
   ```bash
   rustup target add wasm32-unknown-unknown
   cargo install worker-build --version 0.8.1 --locked
   ```

4. **Create KV namespace**
   ```bash
   npx wrangler kv namespace create EMAIL_BOT_KV
   ```
   Copy the `id` from the output and paste it into `wrangler.toml`:
   ```toml
   [[kv_namespaces]]
   binding = "EMAIL_BOT_KV"
   id = "your-kv-id-here"
   ```

5. **Set secrets**
   ```bash
   npx wrangler secret put TELEGRAM_BOT_TOKEN
   npx wrangler secret put TELEGRAM_WEBHOOK_SECRET
   npx wrangler secret put TELEGRAM_CHAT_ID
   npx wrangler secret put GMAIL_CLIENT_ID
   npx wrangler secret put GMAIL_CLIENT_SECRET
   npx wrangler secret put GMAIL_REFRESH_TOKEN
   ```

6. **Deploy**
   Set `TELEGRAM_WEBHOOK_URL` in `wrangler.toml` to your Worker's public HTTPS address ending in `/webhook`.
   ```bash
   npx wrangler deploy
   ```

7. **Set up Telegram** with the webhook secret stored in Wrangler. This registers the webhook and command menu, and sets the bot avatar if it has none.
   ```bash
   curl --fail-with-body -X POST "https://{WORKER_HOST}/setup" -H "Authorization: Bearer ${TELEGRAM_WEBHOOK_SECRET}"
   ```

### Troubleshooting

| Issue | Fix |
|-------|-----|
| Bot doesn't respond | Check webhook: `curl https://api.telegram.org/bot{TOKEN}/getWebhookInfo` |
| Webhook URL changed | Update `TELEGRAM_WEBHOOK_URL`, deploy and call `POST /setup` again. |
| Cron not firing | Run `wrangler tail` for logs, verify cron in `wrangler.toml` |
| Gmail auth errors | Re-generate refresh token via OAuth Playground |
| KV errors | Verify KV namespace ID matches in `wrangler.toml` |

### Architecture

```
Telegram → Cloudflare Worker (/webhook)
                ├── Parse update
                ├── Route to handler
                ├── Call Gmail API (OAuth2 refresh)
                ├── Update mailbox Durable Object state
                └── Reply to Telegram

Cron (*/2 * * * *) → Cloudflare Worker (scheduled)
                ├── Fetch unread from Gmail
                └── Send previews to Telegram

Open full message in chat or Mini App → Mark as read in Gmail
```

### License

MIT

---

<a id="فارسی"></a>
## فارسی

### امکانات

- مشاهده آخرین ایمیل‌ها با دکمه‌های عملیاتی
- جستجوی ایمیل با استفاده از سنتاکس جستجوی Gmail
- پاسخ، انتقال، ستاره‌دار کردن، مهم نشان دادن یا حذف ایمیل‌ها
- پذیرش یا رد دعوت‌نامه‌های تقویم
- اعلان خودکار برای ایمیل‌های خوانده‌نشده (هر ۲ دقیقه)
- جستجو و خواندن متن کامل ایمیل از منوی Inbox در تلگرام. ایمیل پس از باز کردن متن کامل در مینی‌اپ یا زدن Show در چت، خوانده‌شده علامت می‌خورد.
- صفحه‌بندی لیست ایمیل‌ها

### دستورات

| دستور | توضیح |
|-------|-------|
| `/start` یا `/help` | نمایش پیام خوش‌آمدگویی و دستورات موجود |
| `/id` | نمایش شناسه عددی گفت‌وگوی خصوصی، حتی پیش از راه‌اندازی صندوق ایمیل |
| `/list5` | نمایش ۵ ایمیل آخر |
| `/search <query>` | جستجوی ایمیل (سنتاکس Gmail) |
| `/cancel` | لغو عملیات جاری |

**مثال‌های جستجو:**
```
/search from:amazon
/search subject:invoice
/search is:unread
/search has:attachment
/search newer_than:7d
/search label:work
```

### نحوه دریافت کلیدهای API

#### ۱. توکن ربات تلگرام (از طریق @BotFather)

1. تلگرام را باز کنید و **@BotFather** را جستجو کنید
2. `/newbot` را ارسال کنید
3. یک نام نمایشی انتخاب کنید (مثلاً `Gmail Bot`)
4. یک نام کاربری با پسوند `bot` انتخاب کنید (مثلاً `my_gmail_bot`)
5. **توکن ربات** را کپی کنید (مثلاً `123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11`)

#### ۲. شناسه چت تلگرام

پس از استقرار Worker و ثبت وب‌هوک، دستور `/id` را در گفت‌وگوی خصوصی با ربات خود بفرستید. عددی را که ربات برمی‌گرداند در `TELEGRAM_CHAT_ID` وارد کنید. این دستور پیش از پیکربندی صندوق ایمیل نیز کار می‌کند.

#### ۳. احراز هویت Gmail (کنسول Google Cloud)

1. به [کنسول Google Cloud](https://console.cloud.google.com/) بروید
2. یک پروژه جدید بسازید (مثلاً `telegram-gmail-bot`)
3. به **APIs & Services → Library** بروید
4. **Gmail API** را فعال کنید
5. به **APIs & Services → Credentials** بروید
6. **Create Credentials** → **OAuth client ID** را بزنید
7. اگر خواسته شد، ابتدا **OAuth consent screen** را تنظیم کنید:
   - **External** را انتخاب کنید
   - نام اپلیکیشن و ایمیل خود را وارد کنید
   - اسکوپ‌ها را اضافه کنید: `gmail.modify`
   - حساب Google خود را به عنوان کاربر تست اضافه کنید
8. کلاینت OAuth را بسازید:
   - نوع اپلیکیشن: **Web application**
   - نام: `telegram-gmail-bot`
   - Authorized redirect URIs: `https://developers.google.com/oauthplayground` را اضافه کنید
9. **Client ID** و **Client Secret** را کپی کنید

#### ۴. توکن رفرش Gmail (OAuth Playground)

1. به [OAuth Playground](https://developers.google.com/oauthplayground/) بروید
2. روی آیکون چرخ‌دنده (⚙️) در بالا سمت راست کلیک کنید
3. **Use your own OAuth credentials** را تیک بزنید
4. **Client ID** و **Client Secret** خود را وارد کنید
5. این اسکوپ‌ها را انتخاب کنید:
   - `https://www.googleapis.com/auth/gmail.modify`
6. **Authorize APIs** را بزنید
7. با حساب Google خود وارد شوید و اجازه دهید
8. **Exchange authorization code for tokens** را بزنید
9. **Refresh token** را کپی کنید

> **مهم:** توکن رفرش را فوراً ذخیره کنید — فقط یک بار نمایش داده می‌شود.

### استقرار

#### پیش‌نیازها

- Node.js 22.13+ و نسخهٔ پایدار Rust نصب شده باشند
- یک حساب Cloudflare داشته باشید

#### مراحل

1. **نصب Wrangler CLI**
   ```bash
   npm ci
   ```

2. **ورود به Cloudflare**
   ```bash
   npx wrangler login
   ```

3. **نصب ابزارهای ساخت Rust**
   ```bash
   rustup target add wasm32-unknown-unknown
   cargo install worker-build --version 0.8.1 --locked
   ```

4. **ساخت فضای KV**
   ```bash
   npx wrangler kv namespace create EMAIL_BOT_KV
   ```
   `id` خروجی را کپی کنید و در `wrangler.toml` قرار دهید:
   ```toml
   [[kv_namespaces]]
   binding = "EMAIL_BOT_KV"
   id = "your-kv-id-here"
   ```

5. **تنظیم رازها (secrets)**
   ```bash
   npx wrangler secret put TELEGRAM_BOT_TOKEN
   npx wrangler secret put TELEGRAM_WEBHOOK_SECRET
   npx wrangler secret put TELEGRAM_CHAT_ID
   npx wrangler secret put GMAIL_CLIENT_ID
   npx wrangler secret put GMAIL_CLIENT_SECRET
   npx wrangler secret put GMAIL_REFRESH_TOKEN
   ```

6. **استقرار**
   مقدار `TELEGRAM_WEBHOOK_URL` را در `wrangler.toml` به نشانی عمومی HTTPS ورکر با مسیر `/webhook` تنظیم کنید.
   ```bash
   npx wrangler deploy
   ```

7. **راه‌اندازی تلگرام** با رمز وب‌هوک ذخیره‌شده در Wrangler. این درخواست وب‌هوک و منوی دستورها را ثبت می‌کند و اگر ربات عکس ندارد، نشان پروژه را برای آن می‌گذارد.
   ```bash
   curl --fail-with-body -X POST "https://{WORKER_HOST}/setup" -H "Authorization: Bearer ${TELEGRAM_WEBHOOK_SECRET}"
   ```

### عیب‌یابی

| مشکل | راه‌حل |
|------|--------|
| ربات پاسخ نمی‌دهد | وب‌هوک را بررسی کنید: `curl https://api.telegram.org/bot{TOKEN}/getWebhookInfo` |
| نشانی وب‌هوک تغییر کرده است | `TELEGRAM_WEBHOOK_URL` را به‌روزرسانی کنید، ورکر را مستقر کنید و دوباره `POST /setup` را فراخوانی کنید. |
| Cron اجرا نمی‌شود | `wrangler tail` را برای لاگ‌ها اجرا کنید، cron را در `wrangler.toml` بررسی کنید |
| خطاهای احراز هویت Gmail | توکن رفرش را دوباره از OAuth Playground بسازید |
| خطاهای KV | مطمئن شوید شناسه فضای KV در `wrangler.toml` درست است |

### معماری

```
تلگرام → Cloudflare Worker (/webhook)
                ├── تحلیل آپدیت
                ├── مسیریابی به هندلر
                ├── فراخوانی Gmail API (احراز هویت OAuth2)
                ├── به‌روزرسانی وضعیت Durable Object
                └── پاسخ به تلگرام

Cron (*/2 * * * *) → Cloudflare Worker (scheduled)
                ├── دریافت ایمیل‌های خوانده‌نشده از Gmail
                └── ارسال پیش‌نمایش به تلگرام

باز کردن متن کامل در چت یا مینی‌اپ ← علامت‌گذاری به عنوان خوانده‌شده
```

### مجوز

MIT
