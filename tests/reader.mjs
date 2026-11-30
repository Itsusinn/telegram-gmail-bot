import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { chromium } from "playwright-core";

test("Svelte reader preserves email styles, opens links on click, and restores the inbox", async t => {
  const browser = await chromium.launch({channel: process.env.CHROME_CHANNEL || "chrome"});
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 390, height: 760 } });
  const outside = [], errors = [], queries = [];
  page.on("pageerror", error => errors.push(error.message));
  const origin = "https://mail.test";
  const buttonUrl = "https://example.org/settings";
  const body = `<!doctype html><html><head><style>
    .action{background:#2255aa;color:white;border-radius:6px;padding:8px 16px}
    @media(max-width:480px){.action{padding:12px}}
    .banner{background-image:url(https://images.example.org/bg.png)}
    </style></head><body style="background-color:#f0f2f4">
    <table width="600"><tr><td class="banner"><img alt="Brand" src="cid:logo">
    <img alt="Remote image" src="https://images.example.org/banner.png"><p>Finish setting up your account.</p>
    <a class="action" href="${buttonUrl}">完成设置</a></td></tr></table></body></html>`;
  const logo = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aWqkAAAAASUVORK5CYII=";
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.hostname === "telegram.org") return route.fulfill({ contentType: "text/javascript", body:
      `window.Telegram={WebApp:{initData:"fixture",ready(){},expand(){},isVersionAtLeast(){return true},
      openLink(url){window.openedLink=url},BackButton:{onClick(cb){window.goBack=cb},offClick(){},show(){},hide(){}}}}` });
    if (url.origin !== origin) { outside.push(url.hostname); return route.abort(); }
    if (url.pathname === "/api/mail/list") {
      const {query, page: cursor} = route.request().postDataJSON();
      queries.push(query);
      const ids = cursor ? ["html"] : ["plain"];
      return route.fulfill({json:{messages:ids.map(id=>({id, subject:id, sender:"Sender", unread:true})),next:cursor?null:"next"}});
    }
    if (url.pathname === "/api/mail/open") {
      const {id, formatted} = route.request().postDataJSON();
      assert.equal(formatted, true);
      return route.fulfill({json:{subject:id, parts:id==="html"?[{html:body}]:[{text:"完成设置\n<"+buttonUrl+">"}],images:{logo}}});
    }
    const file = url.pathname === "/app" ? "app.html" : url.pathname.slice(1);
    return route.fulfill({path:fileURLToPath(new URL("../dist/" + file, import.meta.url))});
  });

  await page.goto(origin + "/app");
  await page.getByRole("searchbox").fill("from:alice");
  await page.getByRole("button", {name:"Search", exact:true}).click();
  await page.getByRole("button", {name:"Load more"}).click();
  await page.getByRole("button", {name:/Sender, html/}).click();
  const frame = page.frameLocator('iframe[title="Original email"]');
  const action = frame.getByRole("link", {name:"完成设置"});
  await action.waitFor();
  assert.equal(await action.evaluate(e=>getComputedStyle(e).backgroundColor),"rgb(34, 85, 170)");
  assert.equal(await action.evaluate(e=>getComputedStyle(e).paddingTop),"12px");
  assert.equal(await frame.locator("body").evaluate(e=>getComputedStyle(e).backgroundColor),"rgb(240, 242, 244)");
  assert.equal(await frame.getByAltText("Brand").getAttribute("src"),logo);
  assert.equal(await frame.getByAltText("Remote image").getAttribute("src"),null);
  assert.ok(await frame.locator("html").evaluate(e=>e.scrollWidth<=e.clientWidth));
  assert.equal(await page.evaluate(()=>window.openedLink),undefined);
  await action.click();
  assert.equal(await page.evaluate(()=>window.openedLink),buttonUrl);
  await page.evaluate(()=>window.goBack());
  assert.equal(await page.getByRole("searchbox").inputValue(),"from:alice");
  assert.equal(await page.locator(".mail").count(),2);
  await page.getByRole("button", {name:/Sender, plain/}).click();
  await page.locator("#body a").waitFor();
  assert.equal(await page.locator("#body a").textContent(),"完成设置 example.org");
  assert.equal(await page.locator("iframe").count(),0);
  assert.deepEqual(queries,["","from:alice","from:alice"]);
  assert.deepEqual(outside,[]);
  assert.deepEqual(errors,[]);
});
