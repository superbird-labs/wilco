// The full app's page, driven in a real browser with the app's commands stubbed.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright-core';

// served the way the app serves it: the dropdown's folder, with the full app at app/
const ROOT = path.resolve(import.meta.dirname, '../dropdown');
// screenshots go to a scratch folder
const SHOTS = path.resolve(import.meta.dirname, 'shots');
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.woff2': 'font/woff2', '.webp': 'image/webp' };
let server, browser, url;

before(async () => {
  server = http.createServer((req, res) => {
    const f = path.join(ROOT, decodeURIComponent(new URL(req.url, 'http://x').pathname));
    if (!f.startsWith(ROOT) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) { res.writeHead(404); return res.end(); }
    res.writeHead(200, { 'Content-Type': TYPES[path.extname(f)] || 'application/octet-stream' });
    fs.createReadStream(f).pipe(res);
  }).listen(0, '127.0.0.1');
  await new Promise(r => server.once('listening', r));
  url = `http://127.0.0.1:${server.address().port}/app/index.html`;
  browser = await chromium.launch();
  fs.mkdirSync(SHOTS, { recursive: true });
});
after(async () => { await browser?.close(); server?.close(); });

// a small grey PNG standing in for a picture
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAMAAACdt4HsAAAAIGNIUk0AAHomAACAhAAA+gAAAIDoAAB1MAAA6mAAADqYAAAXcJy6UTwAAADAUExURdnc4dfa39bZ3tTX3NLV2tDT2c/S183Q1cvO1MnN0sjL0MbJz8THzcLGy8HEyr/CyL3Bxru/xbq9w7i7wba6wLS4vrO2vLG1u6+zua2xt6yvtqqutKissqaqsaWpr6OnraGlrJ+jqp6iqJygp5qepZido5ebopWZoJOXnpGWnZCUm46SmYyRmIqPlomNlIeLk4WKkYOIj4KGjoCFjH6DinyBiXt/h3l+hXd8hHV6gnR5gHJ3f3B1fW5ze21yemtweDZY1/8AAAAHdElNRQfqDA4WGxz7uEBhAAAAJXRFWHRkYXRlOmNyZWF0ZQAyMDI2LTEyLTE0VDIyOjI3OjI4KzAwOjAwdmEcRQAAACV0RVh0ZGF0ZTptb2RpZnkAMjAyNi0xMi0xNFQyMjoyNzoyOCswMDowMAc8pPkAAAAodEVYdGRhdGU6dGltZXN0YW1wADIwMjYtMTItMTRUMjI6Mjc6MjgrMDA6MDBQKYUmAAAAkklEQVRYw6XBgwEDAADAsM62bdve/v9qRzQBKyARlAhJhCUiElGJmERcIiGRlEhJpCUyElmJnEReoiBRlChJlCUqElWJmkRdoiHRlGhJtCU6El2JnkRfYiAxlBhJjCUmElOJmcRcYiGxlFhJrCU2EluJncRe4iBxlDhJnCUuEleJm8Rd4iHxlHhJvCU+El+Jn/QHWvv4EDQtrq4AAAAASUVORK5CYII=';
const now = Math.floor(Date.now() / 1000);
const SHEETS = [
  { id: 'a', kind: 'ask', title: 'Why is the sky orange at sunset?', created: now - 60, prompt: 'Why is the sky orange at sunset?', seed: 3, model: 'MiniCPM5-15B-A2.5B-Q4_K_M', took_ms: 4200,
    turns: [['user', 'Why is the sky orange at sunset?'], ['assistant', 'At sunset the light crosses **far more air**.\n\n- blue is spent\n- orange arrives'], ['user', 'And at noon?'], ['assistant', 'Less air, so it stays blue.']], text: '', files: [] },
  { id: 'b', kind: 'draw', title: 'A lighthouse on a cliff at dusk', created: now - 3600, prompt: 'A lighthouse on a cliff at dusk', seed: 7, took_ms: 41000, turns: [], text: '', files: ['picture.png'] },
  { id: 'c', kind: 'listen', title: 'monday-call.mp3', created: now - 86400 * 2, prompt: 'monday-call.mp3', seed: 11, took_ms: 3800, model: 'cohere-transcribe', turns: [], text: 'We agreed to ship on Friday.\nAnna takes the notes.', files: [] },
  { id: 'd', kind: 'speak', title: 'Good morning, the kettle is on.', created: now - 86400 * 9, prompt: 'Good morning, the kettle is on.', seed: 19, took_ms: 2900, turns: [], text: '', files: [] },
];
const COMPUTER = { cards: [{ name: 'NVIDIA RTX A1000 Laptop GPU', vram: 4 * 2 ** 30 }], ram: 31 * 2 ** 30, cpu: '12th Gen Intel(R) Core(TM) i7-12700H', threads: 20 };
const MODELS = [
  { id: 'LFM3-1.7B-Q8_0', size: 1.8 * 2 ** 30, roles: ['quick'], state: { kind: 'Unloaded' }, inputs: [], context: 32768, fit: 'Fast', can: { talk: true } },
  { id: 'MiniCPM5-15B-A2.5B-Q4_K_M', size: 9.1 * 2 ** 30, roles: ['talk'], state: { kind: 'Loaded' }, inputs: [], context: 32768, fit: 'Slower', can: { talk: true } },
  { id: 'Huge-400B', size: 200 * 2 ** 30, roles: [], state: { kind: 'Unloaded' }, inputs: [], context: 0, fit: 'TooBig', can: {} },
];

const ROLES = {
  roles: [
    { role: 'talk', current: 'MiniCPM5-15B-A2.5B-Q4_K_M', speaker: null, choices: [
      { id: 'LFM3-1.7B-Q8_0', size: 1.8 * 2 ** 30, fit: 'Fits on the graphics card, fast', folder: '', speakers: [], default_speaker: null },
      { id: 'MiniCPM5-15B-A2.5B-Q4_K_M', size: 9.1 * 2 ** 30, fit: 'Part on the graphics card, slower', folder: '', speakers: [], default_speaker: null }] },
    { role: 'listen', current: 'cohere-transcribe-2.0-nano-Q8_0', speaker: null, choices: [] },
    { role: 'voice', current: 'pocket-tts-en', speaker: 'alba', choices: [
      { id: 'pocket-tts-en', size: 203 * 2 ** 20, fit: 'Runs on the processor', folder: 'pocket-tts', speakers: ['alba', 'jean'], default_speaker: null }] },
    { role: 'voice-to-voice', current: null, speaker: null, choices: [
      { id: 'LFM3-Omni-2B-Q4_K_M', size: 1.5 * 2 ** 30, fit: 'Fits on the graphics card, fast', folder: '', speakers: [], default_speaker: null }] },
  ],
  tried: [],
};

async function open(over = {}) {
  const page = await browser.newPage({ viewport: over.viewport ?? { width: 1200, height: 760 } });
  page.on('dialog', d => { page.__dialog = true; d.dismiss(); });
  await page.addInitScript(s => {
    window.__calls = [];
    let sheets = s.sheets;
    class Channel { constructor() { this.onmessage = () => {}; } }
    window.__TAURI__ = { core: { Channel, invoke: async (cmd, args) => {
      window.__calls.push([cmd, args]);
      if (cmd === 'roles') return window.__roles ?? s.roles;
      if (cmd === 'hear_voice') { window.__hear = args.on; return null; }
      if (cmd === 'list_sheets') return window.__more ? [...window.__more, ...sheets] : sheets;
      if (cmd === 'sheet_file') return s.texts?.[args.name] ?? s.png;
      if (cmd === 'delete_sheet') { sheets = sheets.filter(x => x.id !== args.id); return null; }
      if (cmd === 'this_computer') return s.computer;
      if (cmd === 'search' && window.__searchBy) { if (window.__slowFor?.[args.from]) await window.__slowFor[args.from]; return window.__searchBy[args.from]; }
      if (cmd === 'models') return s.models;
      if (cmd === 'watch_now') { window.__now = args.on; return null; }
      if (args && args.on) window.__ch = { ...window.__ch, [cmd]: args.on };
      // a test holds a call open until it calls window.__release()
      if (window.__hold === cmd) await new Promise(r => { window.__release = r; });
      // replies are plain data: { error } throws, and `plan` is looked up by repo
      let r = cmd in (window.__replies || {}) ? window.__replies[cmd] : (s.replies || {})[cmd];
      if (cmd === 'plan' && r) r = r[args.repo];
      if (r && r.error) throw r.error;
      return r ?? null;
    } } };
  }, { sheets: SHEETS, computer: COMPUTER, models: MODELS, png: PNG, roles: ROLES, ...over });
  await page.goto(url + (over.hash ?? '#sessions'));
  await page.waitForSelector('body[data-sheets]');
  return page;
}
const calls = (page, cmd) => page.evaluate(c => window.__calls.filter(x => x[0] === c), cmd);

test('sessions lists every sheet newest first and opens the newest', async () => {
  const page = await open();
  const titles = await page.locator('.sessions .row[role="option"] .t').allInnerTexts();
  assert.deepEqual(titles, SHEETS.map(s => s.title));
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS[0].title);
  assert.equal(await page.locator('.sheet h3.echo').innerText(), SHEETS[0].title, 'the first question is the headline');
  assert.equal(await page.locator('.sheet h3').getAttribute('data-t'), SHEETS[0].title);
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'typed');
  assert.match(await page.locator('.sheet .meta').innerText(), /^Typed with MiniCPM5, the marshal\. Today \d{2}:\d{2}, 2 questions\.$/);
  assert.equal(await page.locator('.sheet .a strong').innerText(), 'far more air');
  assert.equal(await page.locator('.sheet .a li').count(), 2);
  assert.deepEqual(await page.locator('.sheet .q').allInnerTexts(), ['And at noon?'], 'each later question a line of its own');
  assert.equal(await page.locator('.sheet .turn').count(), 2);
  assert.equal(await page.locator('.side .crewc b').innerText(), 'MiniCPM5');
  assert.match(await page.locator('.side .crewc .portrait').evaluate(e => e.style.getPropertyValue('--c')), /crew-minicpm5\.webp/);
  const facts = await page.locator('.facts').innerText();
  assert.match(facts, /Questions\s*2/);
  assert.match(facts, /The last answer took\s*4 s/);
  assert.match(facts, /When\s*\d{1,2} \w+ \d{4}, \d{2}:\d{2}/);
  await page.click('.side button:text("Go on")');
  assert.deepEqual((await calls(page, 'pick_up')).map(c => c[1]), [{ id: 'a', how: 'go-on' }]);
  assert.equal(await page.evaluate(() => document.activeElement.matches(':focus-visible')), false, 'no ring on the row picked at load');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/app-ask.png` });
});

test('coming back to the window shows what the panel made meanwhile, and keeps the open sheet', async () => {
  const page = await open();
  await page.locator('.sessions .row[role="option"]').nth(1).click();
  const was = await page.locator('.sessions [aria-selected="true"] .t').innerText();
  await page.evaluate(s => { window.__more = [{ ...s, id: 'new-one', title: 'Made in the panel just now' }]; window.dispatchEvent(new Event('focus')); }, SHEETS[0]);
  await page.waitForSelector('.sessions .row[role="option"] .t:text("Made in the panel just now")');
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), was);
  assert.ok(await page.evaluate(() => document.activeElement.getAttribute('aria-selected') === 'true'), 'the keys stay on the open sheet');
});

test('coming back to the window while on This computer stays there', async () => {
  const page = await open();
  await page.click('#computer');
  await page.waitForSelector('body[data-view="computer"]');
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await page.waitForTimeout(300);
  assert.equal(await page.evaluate(() => document.body.dataset.view), 'computer');
});

test('a refresh while the window first loads never moves the reader back to the newest sheet', async () => {
  const page = await open();
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await page.keyboard.press('End');
  await page.waitForTimeout(300);
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS.at(-1).title);
  assert.ok(await page.evaluate(() => document.activeElement.getAttribute('aria-selected') === 'true'));
});

test('a picture, a recording and spoken words open as what they are', async () => {
  const page = await open();
  await page.locator('.sessions .row[role="option"]').nth(1).click();
  await page.waitForFunction(() => document.querySelector('.sheet figure img')?.src.startsWith('data:'));
  assert.equal(await page.locator('.sheet img').getAttribute('src'), `data:image/png;base64,${PNG}`);
  assert.equal(await page.locator('.sheet img').getAttribute('alt'), 'A lighthouse on a cliff at dusk');
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'picture');
  assert.equal(await page.locator('.side .made').count(), 0, 'an old drawing: nothing said of what FLUX was given');
  assert.equal(await page.locator('.side .crewc b').innerText(), 'Drawn by FLUX');
  assert.match(await page.locator('.facts').innerText(), /It took\s*41 s/);
  await page.waitForFunction(() => /Size\s*64 by 64/.test(document.querySelector('.facts').innerText));
  assert.deepEqual(await page.locator('.side .row2 button.tog').allInnerTexts(), ['Draw again'], 'no file to open in an old drawing');
  await page.screenshot({ path: `${SHOTS}/app-draw.png` });
  await page.locator('.sessions .row[role="option"]').nth(2).click();
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'recording');
  assert.equal(await page.locator('.sheet .para p').innerText(), 'We agreed to ship on Friday.\nAnna takes the notes.');
  assert.equal(await page.locator('.sheet .wave').count(), 0, 'an old recording has no strip');
  assert.match(await page.locator('.sheet .meta').innerText(), /^Written out by Cohere Transcribe, the telegraph clerk\. \d+ \w+ \d{2}:\d{2}, 10 words\.$/);
  await page.locator('.sessions .row[role="option"]').nth(3).click();
  assert.equal(await page.locator('.sheet .a').innerText(), 'Good morning, the kettle is on.');
});

test('markdown-shaped untrusted text stays text', async () => {
  const evil = '<img src=x onerror="window.pwned=1"> **<b>bold</b>** `<script>window.pwned=2</script>`';
  const sheets = [
    { ...SHEETS[0], title: evil, turns: [['user', evil], ['assistant', evil]] },
    { ...SHEETS[2], id: 'l', title: evil, text: evil },
  ];
  const page = await open({ sheets });
  assert.equal(await page.locator('.app img[src="x"], .app script, .sheet .body b').count(), 0);
  assert.equal(await page.locator('.sessions .row[role="option"] .t').first().innerText(), evil);
  assert.equal(await page.locator('.sheet h3').innerText(), evil);
  assert.match(await page.locator('.sheet .a').innerText(), /<img src=x onerror="window.pwned=1">/);
  await page.locator('.sessions .row[role="option"]').nth(1).click();
  assert.equal(await page.locator('.sheet .para p').innerText(), evil);
  assert.equal(await page.evaluate(() => window.pwned), undefined);
});

test('the sessions list has the keys first; arrows move in it, Tab goes on to Copy and Delete, Shift+Tab back to search', async () => {
  const page = await open();
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute('aria-selected')), 'true');
  await page.keyboard.press('ArrowDown');
  assert.equal(await page.evaluate(() => document.activeElement.querySelector('.t').textContent), SHEETS[1].title);
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS[1].title);
  await page.keyboard.press('End');
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS[3].title);
  await page.keyboard.press('ArrowUp');
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS[2].title);
  await page.keyboard.press('Tab');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'copy');
  await page.keyboard.press('Tab');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'delete');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Shift+Tab');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'search');
});

test('delete asks first inside the page; Esc keeps the sheet, Delete removes it', async () => {
  const page = await open();
  await page.click('#delete');
  assert.ok(await page.locator('.confirm').isVisible());
  assert.equal(await page.evaluate(() => document.activeElement.id), 'keep');
  await page.screenshot({ path: `${SHOTS}/app-delete.png` });
  await page.keyboard.press('Escape');
  assert.ok(!(await page.locator('.confirm').isVisible()));
  assert.equal(await page.evaluate(() => document.activeElement.id), 'delete');
  assert.equal((await calls(page, 'delete_sheet')).length, 0);
  await page.click('#delete');
  await page.click('#yes');
  await page.waitForFunction(() => document.querySelectorAll('.sessions .row[role="option"]').length === 3);
  assert.deepEqual((await calls(page, 'delete_sheet')).map(c => c[1].id), ['a']);
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS[1].title);
  assert.equal(page.__dialog, undefined, 'no browser dialog');
});

test('with no sheets every page says where they come from', async () => {
  const page = await open({ sheets: [], hash: '' });
  const empty = 'Nothing yet. What you ask, draw and write down lands here.';
  for (const p of ['today', 'sessions', 'pictures']) {
    await page.click(`.rail [data-page="${p}"]`);
    assert.equal(await page.locator(`body[data-view="${p}"] .page:visible .empty`).innerText(), empty, p);
  }
  assert.ok(!(await page.locator('#delete').isVisible()));
});

// the Models page in its List view: the plain table of every model
async function modelList(page) {
  await page.click('.rail [data-page="models"]');
  await page.click('.crew-page .seg button:text("List")');
  await page.waitForSelector('.models tbody tr');
}

test('This computer: the card, memory, processor; Models, List: every model on disk with its size, what it can do, its jobs and how it fits', async () => {
  const page = await open();
  await page.click('#computer');
  await page.waitForFunction(() => document.querySelector('.machine .sub').textContent);
  assert.equal(await page.locator('.machine h2.echo').innerText(), 'This computer.');
  assert.equal(await page.locator('.machine .sub').innerText(), 'NVIDIA RTX A1000, 4 GB. 31 GB of memory, i7-12700H.');
  await page.screenshot({ path: `${SHOTS}/app-computer.png` });
  await modelList(page);
  await page.waitForFunction(() => document.querySelector('.models tbody tr .can')?.textContent);
  const rows = await page.locator('.models tbody tr').allInnerTexts();
  assert.equal(rows.length, 3);
  assert.match(rows[0], /LFM3-1.7B-Q8_0[\s\S]*1.8 GB[\s\S]*Answers[\s\S]*Quick[\s\S]*Fits on the graphics card/);
  assert.match(rows[1], /MiniCPM5-15B-A2.5B-Q4_K_M[\s\S]*Answers what you type[\s\S]*Part on the graphics card/);
  assert.match(rows[2], /Too big for this computer/);
  assert.equal(await page.locator('.models canvas').count(), 3);
  assert.equal(await page.locator('.models button:text("Remove from list")').count(), 3);
  await page.waitForTimeout(200);
  await page.screenshot({ path: `${SHOTS}/app-models-list.png` });
  await page.click('.rail [data-page="sessions"]');
  await page.locator('.sessions .row[role="option"]').first().click();
  assert.ok(await page.locator('.sheet').isVisible());
});

test('a model comes off the list with its files kept, once the engine has started again, and can be put back', async () => {
  const page = await open({ replies: { hidden_models: [], status: { kind: 'Ready' } } });
  await modelList(page);
  assert.match(await page.locator('.crew-page').innerText(), /Its files stay/);
  await page.evaluate(() => { window.__replies = { hidden_models: ['Huge-400B'], status: { kind: 'Starting', text: 'Taking Huge-400B off the list' } }; });
  const before = (await calls(page, 'models')).length;
  const remove = page.locator('.models tr:has-text("Huge-400B") button:text("Remove from list")');
  await remove.click();
  assert.deepEqual((await calls(page, 'list_model'))[0][1], { id: 'Huge-400B', listed: false });
  // the list is read again only when the engine is back; until then the button waits
  assert.ok(await remove.isDisabled(), 'no second press while it starts again');
  await page.waitForTimeout(700);
  assert.equal((await calls(page, 'models')).length, before, 'not read under the restart');
  await page.evaluate(() => { window.__replies = { ...window.__replies, status: { kind: 'Ready' } }; });
  await page.waitForSelector('.off-list li:has-text("Huge-400B")');
  await page.locator('.off-list button:text("Put back")').click();
  assert.deepEqual((await calls(page, 'list_model'))[1][1], { id: 'Huge-400B', listed: true });
  // refused: it says why, in the page, and the button comes back
  await page.evaluate(() => { window.__replies = { list_model: { error: 'Wait for the answer to end: the engine starts again for this.' }, status: { kind: 'Ready' } }; });
  await page.waitForSelector('.models tr:has-text("Huge-400B") button:text("Remove from list"):not([disabled])');
  await page.locator('.models tr:has-text("Huge-400B") button:text("Remove from list")').click();
  await page.waitForSelector('.crew-page .said:text("Wait for the answer to end")');
  assert.ok(!(await page.locator('.models tr:has-text("Huge-400B") button:text("Remove from list")').isDisabled()));
});

test('a model a job uses cannot be removed, and says which job', async () => {
  const page = await open();
  await modelList(page);
  const used = page.locator('.models tr:has-text("MiniCPM5") button:text("Remove from list")');
  assert.ok(await used.isDisabled());
  assert.equal(await used.getAttribute('title'), 'Used for Answers what you type. Choose another model for that job first.');
  assert.ok(!(await page.locator('.models tr:has-text("Huge-400B") button:text("Remove from list")').isDisabled()));
});

test('Add a model shows what is popular as soon as it opens, once', async () => {
  const page = await open({ replies: MORE });
  await page.click('.rail [data-page="models"]');
  await page.click('.crew-page a:text("Add a model")');
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"]');
  assert.ok(await page.locator('.add-page .banner.scene-addmodel').isVisible());
  assert.equal(await page.locator('.add-page h2.echo').innerText(), 'New recruit.');
  assert.deepEqual((await calls(page, 'search')).map(c => c[1]), [{ query: null, from: 'hf' }]);
  await page.click('.add-page a:text("Close")');
  await page.waitForFunction(() => location.hash === '#models');
  await page.click('.crew-page a:text("Add a model")');
  await page.waitForTimeout(200);
  assert.equal((await calls(page, 'search')).length, 1);
});

test('Roles: change a job, hear a voice', async () => {
  const page = await open();
  await page.click('.rail [data-page="roles"]');
  await page.waitForSelector('#board-app .job');
  assert.deepEqual(await page.locator('#board-app .job .job-name').allInnerTexts(),
    ['Answers what you type', 'Writes down speech', 'Reads aloud', 'Hears and answers aloud']);
  assert.equal(await page.locator('.job[data-role="voice"] .model').getAttribute('title'), 'pocket-tts, Alba');
  await page.locator('.job[data-role="talk"] button.job-line').click();
  await page.evaluate(r => { r.roles[0].current = 'LFM3-1.7B-Q8_0'; window.__roles = r; }, structuredClone(ROLES));
  await page.locator('.job[data-role="talk"] .option[data-id="LFM3-1.7B-Q8_0"]').click();
  assert.deepEqual((await calls(page, 'use_for'))[0][1], { role: 'talk', id: 'LFM3-1.7B-Q8_0' });
  await page.waitForFunction(() => document.querySelector('.job[data-role="talk"] .model').title === 'LFM3-1.7B-Q8_0');
  await page.locator('.job[data-role="voice"] button.job-line').click();
  await page.locator('.job[data-role="voice"] button:text("Hear it")').click();
  assert.deepEqual((await calls(page, 'hear_voice'))[0][1].speaker, 'alba');
  await page.evaluate(() => window.__hear.onmessage({ kind: 'Speaking' }));
  await page.waitForSelector('.said:text("Speaking a short sample")');
  await page.screenshot({ path: `${SHOTS}/app-computer-roles.png`, fullPage: true });
});

/* This computer: what is in memory now, what is missing, and the memory used and free */
const NOW = {
  engine: { kind: 'Ready' },
  line: { state: 'Loading', detail: 'minicpm5 · 42%', level: 'work', text: 'Loading minicpm5 · 42%' },
  running: [
    { kind: 'model', id: 'MiniCPM5-15B-A2.5B-Q4_K_M', name: 'MiniCPM5-15B-A2.5B-Q4_K_M, answers what you type', state: 'Loading', progress: 0.42, text: 'Loading, 42%', gpu: 0, ram: 0, act: { label: 'Unload', cmd: 'unload', id: 'MiniCPM5-15B-A2.5B-Q4_K_M' } },
    { kind: 'model', id: 'cohere-transcribe', name: 'cohere-transcribe, writes down speech', state: 'Ready', progress: null, text: 'Ready, 620 MB in memory', gpu: 0, ram: 620 * 2 ** 20, act: { label: 'Unload', cmd: 'unload', id: 'cohere-transcribe' } },
  ],
  missing: [{ job: 'Draws pictures', text: 'No drawing model.', fix: { label: 'Get FLUX 3 Klein, 5.9 GB', cmd: 'get_model', id: 'flux3-image-klein' } }],
  memory: { ram_used: 12.4 * 2 ** 30, ram_total: 31 * 2 ** 30, gpu_used: 1.2 * 2 ** 30, gpu_total: 4 * 2 ** 30 },
  using: [{ role: 'talk', doing: 'answering' }],
};

test('This computer shows what is in memory, the job in use, what is missing, and the memory used and free, live', async () => {
  const page = await open();
  await page.click('#computer');
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), NOW);
  // the gauge (s14 C) heads the page, a dial per memory; the hold's rows (B) under it
  const card = page.locator('.machine .gauges svg.gauge[data-hold="gpu"]');
  await card.locator('.big').waitFor();
  assert.equal(await card.locator('.big').textContent(), '2.8 GB free');
  assert.deepEqual(await card.locator('.sub').allTextContents(), ['1.2 of 4.0 GB used', 'about 492 MB once MiniCPM5 is in']);
  assert.equal(await page.locator('.machine .gauges svg.gauge[data-hold="ram"] .big').textContent(), '18.6 GB free');
  const rows = page.locator('.machine .gauges .cargo[data-hold="gpu"]');
  assert.match(await rows.locator('.cr[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"]').innerText(), /MiniCPM5\s*Loading, 42%[\s\S]*about 1\.7 GB of 4\.0 GB/);
  assert.match(await page.locator('.machine .gauges .cargo[data-hold="ram"] .cr[data-id="cohere-transcribe"]').innerText(), /Cohere Transcribe[\s\S]*620 MB/);
  assert.equal(await page.locator('#running-app .run').count(), 0, 'everything here holds memory: no extra list');
  await page.waitForTimeout(200);
  await page.screenshot({ path: `${SHOTS}/app-running-now.png` });
  await rows.locator('.cr[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"] button.act').click();
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: 'MiniCPM5-15B-A2.5B-Q4_K_M' }]);
  // the jobs live on Roles: the one in use, and what is missing with its one button
  await page.click('.rail [data-page="roles"]');
  await page.waitForSelector('.job[data-role="talk"][data-using]');
  assert.equal(await page.locator('.job[data-role="draw"] .gap-text').innerText(), 'No drawing model.');
  await page.locator('.job[data-role="draw"] button.act').click();
  assert.equal((await calls(page, 'get_model'))[0][1].id, 'flux3-image-klein');
  // a change comes in: it is shown with nothing asked
  const n = (await page.evaluate(() => window.__calls.length));
  await page.evaluate(n => window.__now.onmessage({ ...n, running: [], missing: [], using: [], memory: { ...n.memory, gpu_used: null, gpu_total: null } }), NOW);
  await page.waitForFunction(() => !document.querySelector('.machine .gauges svg.gauge[data-hold="gpu"]'));
  assert.equal(await page.locator('.job[data-role="draw"]').count(), 0);
  assert.match(await page.locator('.machine .gauges').textContent(), /No graphics card found/);
  assert.equal(await page.locator('.machine .gauges svg.gauge').count(), 1, 'the gauge shows memory only');
  assert.equal(await page.evaluate(() => window.__calls.length), n);
});

test('the gauge: each arc as long as its share, faces outside the rim on a short line, the loading arc red with a dashed rest', async () => {
  const page = await open({ hash: '#computer' });
  await page.waitForFunction(() => window.__now);
  const ready = (id, gpu, ram) => ({ kind: 'model', id, name: id, state: 'Ready', progress: null, text: 'Ready', gpu, ram, act: { label: 'Unload', cmd: 'unload', id } });
  await page.evaluate(n => window.__now.onmessage(n), { ...NOW, running: [ready('LFM3-1.7B-Q8_0', 1 * 2 ** 30, 0), NOW.running[0]], memory: { ...NOW.memory, gpu_used: 2.5 * 2 ** 30 } });
  const g = page.locator('.machine svg.gauge[data-hold="gpu"]');
  await g.locator('.big').waitFor();
  const got = await g.evaluate(svg => {
    const rim = svg.querySelector('path.rim'), b = rim.getBBox(), R = b.width / 2, cx = b.x + R, cy = b.y + R, sw = +rim.getAttribute('stroke-width');
    const len = p => p.getTotalLength();
    const arcs = Object.fromEntries([...svg.querySelectorAll('path.arc[data-id]')].map(p => [p.dataset.id, len(p) / len(rim)]));
    const faces = [...svg.querySelectorAll('.face')].map(f => { const r = f.getBBox(); return Math.hypot(r.x + r.width / 2 - cx, r.y + r.height / 2 - cy) - r.width / 2 - (R + sw / 2); });
    return { arcs, faces, leads: svg.querySelectorAll('line.lead').length, red: getComputedStyle(svg.querySelector('path.arc.live')).stroke, rest: svg.querySelector('path.rest')?.getAttribute('stroke-dasharray') };
  });
  // LFM3 1 GB of 4; MiniCPM5 42% in: the 1.5 GB still free is the 58% to come of its card share
  assert.ok(Math.abs(got.arcs['LFM3-1.7B-Q8_0'] - 0.25) < 0.02, `LFM3 ${got.arcs['LFM3-1.7B-Q8_0']}`);
  assert.ok(Math.abs(got.arcs['MiniCPM5-15B-A2.5B-Q4_K_M'] - 0.42 * (1.5 / 0.58) / 4) < 0.02, `MiniCPM5 ${got.arcs['MiniCPM5-15B-A2.5B-Q4_K_M']}`);
  assert.equal(got.faces.length, 2);
  for (const d of got.faces) assert.ok(d > 0, `face clear of the rim by ${d}`);
  assert.equal(got.leads, 2);
  assert.equal(got.red, 'rgb(224, 72, 61)');
  assert.ok(got.rest, 'the room still to come dashed');
  // the words over the faces stay clear of the heading above the dial
  const clear = await page.$$eval('.machine .gw', ws => ws.map(w => { const h = w.querySelector('h3').getBoundingClientRect().bottom; return Math.min(...[...w.querySelectorAll('svg.gauge .nm')].map(t => t.getBoundingClientRect().top)) - h; }));
  for (const c of clear) assert.ok(c >= 4, `labels ${c}px under the title`);
  // no card and eight models: one gauge, every label still clear of its title
  const eight = ['LFM3-1.7B-Q8_0', 'MiniCPM5-x', 'qwen3.6-35b', 'gemma-4-26b', 'nanbeige-3b', 'gemma-4-e2b', 'cohere-transcribe', 'kokoro-82m'].map((id, i) => ready(id, 0, (0.5 + i * 0.4) * 2 ** 30));
  await page.evaluate(n => window.__now.onmessage(n), { ...NOW, running: eight, memory: { ram_used: 20 * 2 ** 30, ram_total: 31 * 2 ** 30, gpu_used: null, gpu_total: null } });
  await page.waitForFunction(() => document.querySelectorAll('.machine svg.gauge').length === 1 && document.querySelectorAll('.machine svg.gauge .face').length === 8);
  const top = await page.$eval('.machine .gw', w => Math.min(...[...w.querySelectorAll('svg.gauge .nm')].map(t => t.getBoundingClientRect().top)) - w.querySelector('h3').getBoundingClientRect().bottom);
  assert.ok(top >= 4, `labels ${top}px under the title`);
  await page.screenshot({ path: `${SHOTS}/app-computer-eight.png` });
  assert.equal(await page.evaluate(() => document.querySelector('.machine').getAnimations({ subtree: true }).length), 0, 'nothing moves');
});

test('opened from the dropdown, the full app starts on This computer', async () => {
  const page = await open({ hash: '#computer' });
  await page.waitForSelector('.machine .sub');
  assert.equal(await page.evaluate(() => document.body.dataset.view), 'computer');
  await page.evaluate(() => { document.body.dataset.view = 'sheet'; window.dispatchEvent(new HashChangeEvent('hashchange')); });
  await page.waitForFunction(() => document.body.dataset.view === 'computer');
});

/* Get more: on This computer, never in the dropdown */
const GB = 2 ** 30;
const MORE = {
  search: [
    { repo: 'ggml-org/gemma-4-E2B-it-GGUF', downloads: 900, vision: true },
    { repo: 'ggml-org/Qwen4-35B-A3B-GGUF', downloads: 800, vision: true },
  ],
  plan: {
    'ggml-org/Qwen4-35B-A3B-GGUF': { repo: 'ggml-org/Qwen4-35B-A3B-GGUF', quant: 'Q4_K_M', files: [], size: 31.2 * GB, fit: 'TooBig' },
    'ggml-org/gemma-4-E2B-it-GGUF': { repo: 'ggml-org/gemma-4-E2B-it-GGUF', quant: 'Q4_0', files: [], size: 3.2 * GB, fit: 'Slower' },
  },
  status: { kind: 'Ready' },
};
const found = (page, repo) => page.locator(`.more .row[data-repo="${repo}"]`);

test('get more finds models, says how each fits, and downloads with progress and Stop', async () => {
  const page = await open({ replies: MORE, hash: '#models/add' });
  await page.press('#find', 'Enter');
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .meta:text("3.2 GB")');
  const small = found(page, 'ggml-org/gemma-4-E2B-it-GGUF');
  const big = found(page, 'ggml-org/Qwen4-35B-A3B-GGUF');
  assert.equal(await small.locator('.name').innerText(), 'gemma-4-E2B-it');
  assert.equal(await small.locator('.fit b').innerText(), 'Runs, split with memory');
  assert.equal(await big.locator('.fit b').innerText(), 'Too big for this computer');
  assert.equal(await big.locator('button:text("Download")').count(), 0, 'no download for one that cannot run here');
  assert.equal(await page.locator('.add-page .hint').innerText(), '2 files that suit Wilco');
  await page.locator('.more').evaluate(e => e.scrollIntoView({ block: 'end' }));
  await page.screenshot({ path: `${SHOTS}/app-get-more.png` });
  await small.locator('button:text("Download")').click();
  assert.deepEqual((await calls(page, 'download'))[0][1].repo, 'ggml-org/gemma-4-E2B-it-GGUF');
  await page.evaluate(() => window.__ch.download.onmessage({ kind: 'Progress', done: 1.2 * 2 ** 30, total: 3.2 * 2 ** 30 }));
  assert.equal(await small.locator('.live').innerText(), '1.2 of 3.2 GB');
  assert.ok(await small.evaluate(e => e.classList.contains('dl') && e.parentElement.firstElementChild === e), 'its own card, above the results');
  await page.waitForTimeout(100);
  await page.evaluate(() => window.__ch.download.onmessage({ kind: 'Progress', done: 1.4 * 2 ** 30, total: 3.2 * 2 ** 30 }));
  assert.match(await small.locator('.status').innerText(), /^Downloading\. 1\.4 of 3\.2 GB, [\d.]+ MB a second, about [\d\w ]+ left$/);
  assert.equal(await small.locator('.live').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'red while it downloads');
  await page.screenshot({ path: `${SHOTS}/app-add-model.png` });
  await small.locator('button:text("Stop")').click();
  assert.equal((await calls(page, 'stop_download')).length, 1);
  await page.evaluate(() => window.__ch.download.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  assert.equal(await small.locator('.live').innerText(), 'Stopped.');
});

const LINK = { url: 'https://cdn.example/xet/9f8e7d?sig=1', name: 'm-Q4_K_M.gguf', size: 3.2 * GB, sha256: null, fit: 'Slower' };
const TYPED = 'https://huggingface.co/u/m/resolve/main/m-Q4_K_M.gguf';
const LOCAL = { path: '/home/u/Models/x-Q4.gguf', name: 'x-Q4.gguf', size: 2 * GB, fit: 'Fast' };

test('ModelScope searches, plans and downloads with from', async () => {
  const page = await open({ replies: MORE, hash: '#models/add' });
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .meta:text("3.2 GB")');
  await page.click('.add-page .from button:text("ModelScope")');
  assert.equal(await page.locator('#find').getAttribute('placeholder'), 'Find a model on ModelScope');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'search' && c[1].from === 'modelscope'));
  assert.deepEqual((await calls(page, 'search')).at(-1)[1], { query: null, from: 'modelscope' });
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .meta:text("3.2 GB")');
  assert.deepEqual((await calls(page, 'plan')).at(-1)[1].from, 'modelscope');
  const small = found(page, 'ggml-org/gemma-4-E2B-it-GGUF');
  await page.mouse.move(0, 0);
  await page.screenshot({ path: `${SHOTS}/app-add-modelscope.png` });
  assert.equal(await small.locator('.fit b').innerText(), 'Runs, split with memory');
  assert.equal(await found(page, 'ggml-org/Qwen4-35B-A3B-GGUF').locator('.fit b').innerText(), 'Too big for this computer');
  await small.locator('button:text("Download")').click();
  const d = (await calls(page, 'download')).at(-1)[1];
  assert.deepEqual([d.repo, d.from], ['ggml-org/gemma-4-E2B-it-GGUF', 'modelscope']);
});

test('a link shows its size, fit and checksum before the yes', async () => {
  const page = await open({ replies: { ...MORE, probe_link: LINK }, hash: '#models/add' });
  await page.fill('#link', TYPED);
  await page.click('.add-page form.link button:text("Look")');
  const row = found(page, 'link:m-Q4_K_M.gguf');
  await row.waitFor();
  assert.equal(await row.locator('.name').innerText(), 'm-Q4_K_M');
  await page.mouse.move(0, 0);
  await page.screenshot({ path: `${SHOTS}/app-add-link.png` });
  assert.match(await row.locator('.meta').innerText(), /3\.2 GB/);
  assert.equal(await row.locator('.fit b').innerText(), 'Runs, split with memory');
  assert.equal(await row.locator('.warn').innerText(), 'The host publishes no checksum for this file, so Wilco cannot check it arrived whole.');
  await row.locator('button:text("Download")').click();
  const d = (await calls(page, 'download_link')).at(-1)[1];
  assert.deepEqual([d.url, d.size], [TYPED, LINK.size], 'the typed link goes back, not the final address');
});

test('a link with a checksum has no warning; one too big has no Download; an error shows and Look comes back', async () => {
  const page = await open({ replies: { ...MORE, probe_link: { ...LINK, sha256: 'a'.repeat(64) } }, hash: '#models/add' });
  await page.fill('#link', LINK.url);
  await page.click('.add-page form.link button:text("Look")');
  await found(page, 'link:m-Q4_K_M.gguf').waitFor();
  assert.equal(await page.locator('.more .warn').count(), 0);
  await page.evaluate(t => { window.__replies = { probe_link: { ...t, fit: 'TooBig' } }; }, LINK);
  await page.click('.add-page form.link button:text("Look")');
  await page.waitForFunction(() => document.querySelector('.more .fit b')?.textContent === 'Too big for this computer');
  assert.equal(await page.locator('.more button:text("Download")').count(), 0);
  await page.evaluate(() => { window.__replies = { probe_link: { error: 'Only https:// links can be added.' } }; });
  await page.click('.add-page form.link button:text("Look")');
  await page.waitForSelector('.more .note:text("Only https:// links can be added.")');
  assert.equal(await page.locator('.add-page form.link button:text("Look")').isEnabled(), true);
});

test('from this computer: copy or use where it is', async () => {
  for (const [label, symlink] of [['Copy into models', false], ['Use where it is', true]]) {
    const page = await open({ replies: { ...MORE, pick_model_file: LOCAL }, hash: '#models/add' });
    await page.click('#from-computer');
    const row = found(page, 'file:x-Q4.gguf');
    await row.waitFor();
    assert.equal(await row.locator('.name').innerText(), 'x-Q4');
    await page.mouse.move(0, 0);
    if (!symlink) await page.screenshot({ path: `${SHOTS}/app-add-computer.png` });
    assert.equal(await row.locator('.fit b').innerText(), 'Runs on the graphics card');
    assert.deepEqual(await row.locator('button').allInnerTexts(), ['Copy into models', 'Use where it is']);
    await row.locator(`button:text("${label}")`).click();
    assert.deepEqual((await calls(page, 'add_file')).map(c => [c[1].path, c[1].symlink]), [[LOCAL.path, symlink]]);
  }
  const none = await open({ replies: { pick_model_file: null }, hash: '#models/add' });
  await none.waitForSelector('.more .note');
  await none.click('#from-computer');
  await none.waitForTimeout(200);
  assert.equal(await none.locator('.more .row').count(), 0);
  assert.equal(await none.locator('#from-computer').isEnabled(), true);
});

test('hostile names from ModelScope and links stay text', async () => {
  const bad = '<img src=x onerror=window.__x=1>';
  const repo = `x/${bad}-GGUF`;
  const page = await open({ replies: { search: [{ repo, downloads: 1, vision: false }], plan: { [repo]: { repo, quant: 'Q4_K_M', files: [], size: GB, fit: 'Fast' } }, probe_link: { ...LINK, name: `${bad}.gguf`, sha256: 'b'.repeat(64) }, status: { kind: 'Ready' } }, hash: '#models/add' });
  await page.click('.add-page .from button:text("ModelScope")');
  await page.waitForSelector('.more .row .name');
  assert.equal(await page.locator('.more .row .name').first().innerText(), bad);
  await page.fill('#link', LINK.url);
  await page.click('.add-page form.link button:text("Look")');
  await page.waitForFunction(b => document.querySelector('.more .row .name')?.textContent === b, bad);
  assert.equal(await page.locator('.more img[src="x"]').count(), 0);
  assert.equal(await page.evaluate(() => window.__x), undefined);
});

test('a slow Hugging Face reply landing after switching to ModelScope leaves the ModelScope rows', async () => {
  const page = await open({ replies: MORE, hash: '#models/add' });
  await page.waitForSelector('.more .row');
  await page.evaluate(() => {
    const row = repo => ({ repo, downloads: 1, vision: false });
    window.__searchBy = { hf: [row('hf/late-GGUF')], modelscope: [row('ms/first-GGUF')] };
    window.__slowFor = { hf: new Promise(res => { window.__lateHf = res; }) };
  });
  await page.fill('#find', 'x');
  await page.press('#find', 'Enter');
  await page.evaluate(() => { window.__hold = 'plan'; });
  await page.click('.add-page .from button:text("ModelScope")');
  await page.waitForSelector('.more .row[data-repo="ms/first-GGUF"]');
  await page.evaluate(() => window.__lateHf());
  await page.waitForTimeout(300);
  // a plan landing redraws the list from what was found
  await page.waitForFunction(() => window.__release);
  await page.evaluate(() => { window.__hold = null; window.__release(); });
  await page.waitForTimeout(300);
  assert.deepEqual(await page.locator('.more .row').evaluateAll(es => es.map(e => e.dataset.repo)), ['ms/first-GGUF']);
});

test('a disabled button says why in one line', async () => {
  const gem = 'ggml-org/gemma-4-E2B-it-GGUF', qw = 'ggml-org/Qwen4-35B-A3B-GGUF';
  const plan = { ...MORE.plan, [qw]: { ...MORE.plan[qw], size: 2 * GB, fit: 'Slower' } };
  const page = await open({ replies: { ...MORE, plan }, hash: '#models/add' });
  await found(page, qw).locator('button:text("Download")').waitFor();
  await found(page, gem).locator('button:text("Download")').click();
  await page.waitForFunction(() => window.__ch?.download);
  await page.evaluate(() => window.__ch.download.onmessage({ kind: 'Progress', done: 1, total: 2 ** 31 }));
  const other = found(page, qw);
  assert.equal(await other.locator('button:text("Download")').isDisabled(), true);
  assert.equal(await other.locator('.why').innerText(), 'A download is running. Wait for it, or stop it.');
  const again = await open({ replies: MORE, hash: '#models/add' });
  await again.waitForSelector('.more .row .meta:text("3.2 GB")');
  await again.evaluate(() => { window.__hold = 'plan'; });
  await again.click('.add-page .from button:text("ModelScope")');
  await again.waitForSelector('.more .row .why');
  assert.equal(await again.locator('.more .row .why').first().innerText(), 'Checking how it fits…');
});

test('the Add page bars follow the fit word, and a row with no usable version has no button', async () => {
  const gem = 'ggml-org/gemma-4-E2B-it-GGUF', qw = 'ggml-org/Qwen4-35B-A3B-GGUF';
  const page = await open({ replies: { ...MORE, plan: { [gem]: { error: 'This one has no version that runs here.' }, [qw]: MORE.plan[qw] } }, hash: '#models/add' });
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), AFULL);
  await page.press('#find', 'Enter');
  await found(page, qw).locator('.fit .tb').waitFor();
  const w = await found(page, qw).locator('.fit .tb i').evaluateAll(es => es.map(e => e.style.getPropertyValue('--w')));
  assert.deepEqual(w, ['100%', '100%'], 'too big fills both bars');
  assert.equal(await found(page, gem).locator('.fit b').innerText(), 'This one has no version that runs here.');
  assert.equal(await found(page, gem).locator('button').count(), 0, 'no greyed-out Download');
});

test('the link field has a link icon, not the magnifier', async () => {
  const page = await open({ replies: MORE, hash: '#models/add' });
  const d = await page.locator('.add-page form.link .search svg path').first().getAttribute('d');
  assert.match(d, /^M10 13a5 5 0 0 0 7\.54/);
  assert.equal(await page.locator('.add-page form.link .search svg').count(), 1);
  assert.equal(await page.locator('.add-page form.find .search svg').count(), 1);
});

test('typing in get more searches', async () => {
  const page = await open({ replies: MORE, hash: '#models/add' });
  await page.fill('#find', 'coder');
  await page.press('#find', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'search' && c[1].query === 'coder'));
});

test('after a download the page follows the restart and lists the new model', async () => {
  const page = await open({ replies: MORE, hash: '#models/add' });
  await page.press('#find', 'Enter');
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .meta:text("3.2 GB")');
  await found(page, 'ggml-org/gemma-4-E2B-it-GGUF').locator('button:text("Download")').click();
  const before = (await calls(page, 'models')).length;
  await page.evaluate(() => { window.__replies = { status: { kind: 'Starting', text: 'Adding the new model' } }; window.__ch.download.onmessage({ kind: 'Done' }); });
  await page.waitForTimeout(600);
  await page.evaluate(() => { window.__replies = { status: { kind: 'Ready' } }; });
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .live:text("Added to the crew.")');
  assert.ok((await calls(page, 'models')).length > before);
  await page.evaluate(() => { window.__replies = { status: { kind: 'Starting', text: 'x' } }; });
});

test('a restart that fails after a download says why', async () => {
  const page = await open({ replies: MORE, hash: '#models/add' });
  await page.press('#find', 'Enter');
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .meta:text("3.2 GB")');
  await found(page, 'ggml-org/gemma-4-E2B-it-GGUF').locator('button:text("Download")').click();
  await page.evaluate(() => { window.__replies = { status: { kind: 'Starting', text: 'x' } }; window.__ch.download.onmessage({ kind: 'Done' }); });
  await page.waitForTimeout(600);
  await page.evaluate(() => { window.__replies = { status: { kind: 'Failed', text: 'The engine did not start.' } }; });
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .live:text("The engine did not start.")');
});

test('the rail says what the machine is doing on every page, with the graphics card meter, red only while it works', async () => {
  const page = await open();
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), NOW);
  await page.waitForFunction(() => document.querySelector('.rail .doing-now').textContent === 'Loading minicpm5 · 42%');
  assert.equal(await page.locator('.rail .gpu').innerText(), 'Graphics card, 1.2 of 4.0 GB');
  assert.ok(await page.locator('.app.live .rail .meter .ours').count(), 'live while it works');
  await page.screenshot({ path: `${SHOTS}/app-doing-now.png` });
  await page.evaluate(n => window.__now.onmessage({ ...n, line: { state: 'Ready', detail: 'minicpm5 in memory', level: 'rest', text: 'Ready, minicpm5 in memory' } }), NOW);
  await page.waitForFunction(() => document.querySelector('.rail .doing-now').textContent === 'Ready, minicpm5 in memory');
  assert.equal(await page.locator('.app.live').count(), 0);
  // no graphics card: the memory instead, never NaN
  await page.evaluate(n => window.__now.onmessage({ ...n, memory: { ...n.memory, gpu_used: null, gpu_total: null } }), NOW);
  await page.waitForFunction(() => document.querySelector('.rail .gpu').textContent === 'Memory, 12.4 of 31.0 GB');
});

test('a conversation with pictures in it shows every turn, each picture where it was drawn', async () => {
  const talk = { id: 'p', kind: 'draw', title: 'Draw me a picture of a fox.', created: now, prompt: 'Draw me a picture of a fox.', seed: 5, model: 'gemma-4-e2b', took_ms: 3000,
    turns: [['user', 'Draw me a picture of a fox.'], ['picture', 'picture.png'], ['user', 'What do you think about it?'], ['assistant', 'A calm brown fox.'], ['user', 'And a cat.'], ['picture', 'picture-2.png']],
    text: '', files: ['picture.png', 'picture-2.png'] };
  const page = await open({ sheets: [talk, ...SHEETS] });
  await page.waitForFunction(() => document.querySelectorAll('.sheet figure.picture img[src^="data:"]').length === 2);
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'typed', 'a drawing talked about reads as a conversation');
  assert.deepEqual(await page.locator('.sheet .q').allInnerTexts(), ['What do you think about it?', 'And a cat.']);
  assert.equal(await page.locator('.sheet .a').innerText(), 'A calm brown fox.');
  const asked = (await calls(page, 'sheet_file')).map(c => c[1].name);
  assert.ok(asked.includes('picture.png') && asked.includes('picture-2.png'), asked.join());
  assert.equal(await page.locator('.side .crewc b').innerText(), 'Gemma 4 E2B');
});

/* Task 22: each kind of session opens as its own page (s15 F-J) */
const CALL = { id: 'call', kind: 'ask', title: 'Planning the move to the barn', created: now - 30, prompt: 'Planning the move to the barn', seed: 1, model: 'qwen3.6-35b-a3b-IQ4_XS', took_ms: 3000, text: '', files: [],
  turns: [['user', 'Planning the move to the barn'], ['assistant', 'Good space for it.'], ['user', 'Wait, how much?'], ['assistant', 'Run a second line']],
  calls: [{ model: 'qwen3.6-35b-a3b-IQ4_XS', started: now - 30, ms: 43000, turns: [
    { who: 'them', text: 'Evening. What is on your mind?', at: 2000, ms: 2000 },
    { who: 'you', text: 'I am moving the workshop into the old barn.', at: 5000, ms: 5000 },
    { who: 'them', text: 'Run a second line with its own breaker, and keep the heater on the old one.', said: 'Run a second line with its own', at: 27000, ms: 12000 },
    { who: 'you', text: 'Wait, how much does a second line cost?', at: 39000, ms: 4000 },
  ] }] };
const JOB = { id: 'job', kind: 'ask', title: 'Does my lease follow the notice rules?', created: now - 40, prompt: 'Does my lease follow the notice rules?', seed: 1, model: 'qwen3.6-35b-a3b-IQ4_XS', took_ms: 41000, text: '', files: ['attached-1.txt', 'attached-2.txt'],
  turns: [['user', 'Does my lease follow the notice rules?'], ['assistant', 'Mostly. Ask for that in writing.']],
  steps: [{ tool: 'doc', text: 'Read lease-2026.pdf, 14 pages', ms: 6200, failed: false }, { tool: 'globe', text: 'Read linia.ro/notice-rules', ms: 2900, failed: false }, { tool: 'monitor', text: 'Not done: you said no', ms: 100, failed: true }],
  attached: [{ name: 'lease-2026.pdf', kind: 'document', from: '/home/me/lease-2026.pdf', pages: 14, text_file: 'attached-1.txt' }, { name: 'linia.ro/notice-rules', kind: 'page', from: 'https://linia.ro/notice-rules', pages: 1, text_file: 'attached-2.txt' }] };
const DRAWN = { ...SHEETS[1], id: 'drawn', created: now - 50, title: 'A scout sketching the canyon', prompt: 'A scout sketching the canyon', took_ms: 38000,
  turns: [['user', 'A scout sketching the canyon'], ['picture', 'picture.png']], drawn: { prompt: 'A scout in a long coat sits on the canyon rim.', path: '/home/me/Pictures/Wilco/scout-canyon.png', steps: 8 } };
const HEARD = { ...SHEETS[2], id: 'heard', title: 'barn-walkthrough.m4a', took_ms: 9000, text: 'Right, this is the barn. Power comes in at the back wall.',
  recording: { length_ms: 134000, bytes: 2.1 * 2 ** 20, parts: [{ at_ms: 0, text: 'Right, this is the barn.' }, { at_ms: 31000, text: 'Power comes in at the back wall.' }], peaks: Array.from({ length: 268 }, (_, i) => (i % 7) * 10) } };
const openKind = async (page, title) => { await page.locator(`.sessions .row[role="option"]:has(.t:text("${title}"))`).click(); };

test('list rows say each kind: a face, a tile, the crew, the kind and its length', async () => {
  const photo = { ...SHEETS[0], id: 'ph', title: 'What is written on this receipt?', model: 'gemma-4-26b-a4b', files: ['photo.jpg'] };
  const page = await open({ sheets: [CALL, JOB, DRAWN, HEARD, photo] });
  const smalls = await page.locator('.sessions .row small').allInnerTexts();
  assert.deepEqual(smalls, ['Qwen3.6, call, 43 s', 'Qwen3.6, a document and a page', 'FLUX, picture, 38 s', 'Gemma 4 26B, a photo', 'Cohere Transcribe, written out, 2:14']);
  const tiles = await page.locator('.sessions .row .fb .k').evaluateAll(ks => ks.map(k => k.dataset.kind));
  assert.deepEqual(tiles, ['call', 'documents', 'picture', 'photo', 'recording']);
  await page.screenshot({ path: `${SHOTS}/app-sessions-kinds.png` });
});

test('a call opens as the tape: portrait, who talked when, the dispatch log with a cut answer faint', async () => {
  const page = await open({ sheets: [CALL, ...SHEETS], viewport: { width: 1440, height: 900 } });
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'call');
  assert.match(await page.locator('.sheet-h .port').evaluate(e => e.style.getPropertyValue('--c')), /crew-qwen36\.webp/);
  assert.match(await page.locator('.sheet .meta').innerText(), /^Call with Qwen3\.6, the old sheriff\. Today \d{2}:\d{2}, 43 s, you cut in once\.$/);
  assert.deepEqual(await page.locator('.rib .lane > span').allInnerTexts(), ['Qwen3.6', 'You']);
  assert.equal(await page.locator('.rib .lane').first().locator('b').count(), 2);
  assert.equal(await page.locator('.rib .lane').nth(1).locator('b').count(), 2);
  const bar = await page.locator('.rib .lane').first().locator('b').nth(1).evaluate(e => [e.style.getPropertyValue('--l'), e.style.getPropertyValue('--w')]);
  assert.deepEqual(bar, [`${(100 * 27000) / 43000}%`, `${(100 * 12000) / 43000}%`]);
  assert.equal(await page.locator('.rib .tk span').last().innerText(), '0:43');
  assert.deepEqual(await page.locator('.dlog .ln > time').allInnerTexts(), ['0:02', '0:05', '0:27', '0:39']);
  assert.equal(await page.locator('.dlog .ln.you').count(), 2);
  assert.equal(await page.locator('.dlog .ln.you .tile svg').count(), 2, 'a mic tile on your lines');
  assert.equal(await page.locator('.dlog .ln:not(.you) .crew').count(), 2);
  const cut = page.locator('.dlog .ln').nth(2);
  assert.equal(await cut.locator('p').innerText(), 'Run a second line with its own breaker, and keep the heater on the old one.');
  assert.equal(await cut.locator('.cut').innerText(), 'breaker, and keep the heater on the old one.');
  assert.equal(await cut.locator('.mark').count(), 1);
  assert.equal(await cut.locator('.len').innerText(), '12 s, cut');
  assert.equal(await cut.locator('.len svg path').count(), 1, 'a strand drawn for the voice');
  assert.equal(await page.locator('.dlog .ln.you .len').first().innerText(), '');
  await page.screenshot({ path: `${SHOTS}/app-session-call.png` });
});

test('a call without times still opens: no strip, no times, the lines in order; two calls are two tapes', async () => {
  const bare = { ...CALL, calls: [{ model: CALL.calls[0].model, turns: CALL.calls[0].turns.map(({ who, text }) => ({ who, text })) }] };
  const page = await open({ sheets: [bare] });
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'call');
  assert.equal(await page.locator('.rib').count(), 0);
  assert.deepEqual(await page.locator('.dlog .ln > time').allInnerTexts(), ['', '', '', '']);
  assert.match(await page.locator('.sheet .meta').innerText(), /^Call with Qwen3\.6, the old sheriff\. Today \d{2}:\d{2}\.$/);
  assert.equal(await page.locator('.sessions .row small').innerText(), 'Qwen3.6, call');
  const two = { ...CALL, calls: [CALL.calls[0], { ...CALL.calls[0], model: 'gemma-4-e2b-it', started: now - 10, ms: 9000, turns: CALL.calls[0].turns.slice(0, 2).map(t => ({ ...t, said: undefined })) }] };
  const p2 = await open({ sheets: [two] });
  assert.equal(await p2.locator('.sheet .rib').count(), 2);
  assert.equal(await p2.locator('.callh').count(), 2);
  assert.match(await p2.locator('.sheet .meta').innerText(), /^2 calls with Gemma 4 E2B, the saloon keeper\. Today \d{2}:\d{2}, 52 s, you cut in once\.$/);
  assert.equal(await p2.locator('.sessions .row small').innerText(), 'Gemma 4 E2B, 2 calls, 52 s');
});

test('the address sessions/<id> opens that session, also one made after the window opened', async () => {
  const page = await open({ sheets: [CALL, ...SHEETS], hash: '#sessions/b' });
  await page.waitForFunction(() => document.querySelector('.sheet h3')?.textContent === 'A lighthouse on a cliff at dusk');
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS[1].title);
  await page.evaluate(s => { window.__more = [{ ...s, id: 'fresh', title: 'Just hung up' }]; location.hash = 'sessions/fresh'; }, CALL);
  await page.waitForFunction(() => document.querySelector('.sheet h3')?.textContent === 'Just hung up');
  assert.equal(await page.evaluate(() => document.body.dataset.view), 'sessions');
});

test('a tool job opens with its trail laid open, failures in red, and what it used', async () => {
  const page = await open({ sheets: [JOB, ...SHEETS], viewport: { width: 1440, height: 900 } });
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'job');
  assert.match(await page.locator('.sheet .meta').innerText(), /^Qwen3\.6 read a document and a page\. Today \d{2}:\d{2}, 41 s\.$/);
  assert.deepEqual(await page.locator('.sheet .trail .st .t').allInnerTexts(), ['Read lease-2026.pdf, 14 pages', 'Read linia.ro/notice-rules', 'Not done: you said no']);
  assert.deepEqual(await page.locator('.sheet .trail .st time').allInnerTexts(), ['6.2 s', '2.9 s', '']);
  assert.equal(await page.locator('.sheet .trail .st.fail').count(), 1);
  assert.equal(await page.locator('.sheet .trail .st.fail .t').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  assert.equal(await page.locator('.sheet .a').innerText(), 'Mostly. Ask for that in writing.');
  assert.equal(await page.locator('.used h4').innerText(), 'Used');
  assert.deepEqual(await page.locator('.used .doc b').allInnerTexts(), ['lease-2026.pdf', 'linia.ro/notice-rules']);
  assert.deepEqual(await page.locator('.used .doc small').allInnerTexts(), ['14 pages', 'https://linia.ro/notice-rules']);
  assert.equal(await page.locator('.side .crewc b').innerText(), 'Qwen3.6');
  await page.screenshot({ path: `${SHOTS}/app-session-job.png` });
});

test('a picture is the page: the drawing large, what FLUX was given, the painter, the facts, Open, Show in folder, Draw again', async () => {
  const page = await open({ sheets: [DRAWN, ...SHEETS], viewport: { width: 1440, height: 900 } });
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'picture');
  await page.waitForFunction(() => document.querySelector('.sheet figure img')?.src.startsWith('data:'));
  assert.equal(await page.locator('.sheet h3').innerText(), 'A scout sketching the canyon');
  assert.equal(await page.locator('.side .made b').innerText(), 'What FLUX made of your words');
  assert.equal(await page.locator('.side .made span').innerText(), 'A scout in a long coat sits on the canyon rim.');
  assert.equal(await page.locator('.side .crewc b').innerText(), 'Drawn by FLUX');
  assert.equal(await page.locator('.side .crewc span').innerText(), 'The painter. Draws from a few words.');
  const facts = await page.locator('.facts').innerText();
  assert.match(facts, /It took\s*38 s, 8 steps/);
  assert.match(facts, /Saved in\s*Pictures, Wilco, scout-canyon\.png/);
  await page.click('.side button:text("Open")');
  await page.click('.side button:text("Show in folder")');
  await page.click('.side button:text("Draw again")');
  assert.deepEqual((await calls(page, 'open_picture')).map(c => c[1]), [{ path: DRAWN.drawn.path }, { path: DRAWN.drawn.path, folder: true }]);
  assert.deepEqual((await calls(page, 'pick_up')).map(c => c[1]), [{ id: 'drawn', how: 'draw-again' }]);
  await page.screenshot({ path: `${SHOTS}/app-session-picture.png` });
});

test('where Draw is off a picture has no Draw again', async () => {
  const page = await open({ sheets: [DRAWN, ...SHEETS], replies: { can: { draw: 'Draw is not on Linux ARM yet.' } }, viewport: { width: 1440, height: 900 } });
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'picture');
  assert.deepEqual(await page.locator('.side .row2 button.tog').allInnerTexts(), ['Open', 'Show in folder']);
});

test('a recording opens as the clerk page: the strip with a tick per part, the words with their times, Ask about it', async () => {
  const page = await open({ sheets: [HEARD, ...SHEETS], viewport: { width: 1440, height: 900 } });
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'recording');
  assert.match(await page.locator('.sheet-h .port').evaluate(e => e.style.getPropertyValue('--c')), /crew-cohere\.webp/);
  assert.match(await page.locator('.sheet .meta').innerText(), /^Written out by Cohere Transcribe, the telegraph clerk\. \d+ \w+ \d{2}:\d{2}, 2 min 14 s, 12 words\.$/);
  assert.ok(await page.locator('.wave rect').count() > 100, 'the sound as bars');
  assert.equal(await page.locator('.wave .tick').count(), 2);
  assert.deepEqual(await page.locator('.sound .tk span').allInnerTexts(), ['0:00', '0:31', '2:14']);
  assert.deepEqual(await page.locator('.para > time').allInnerTexts(), ['0:00', '0:31']);
  assert.deepEqual(await page.locator('.para p').allInnerTexts(), ['Right, this is the barn.', 'Power comes in at the back wall.']);
  const facts = await page.locator('.facts').innerText();
  assert.match(facts, /File\s*barn-walkthrough\.m4a, 2\.1 MB/);
  assert.match(facts, /Length\s*2 min 14 s/);
  assert.match(facts, /Written out in\s*9 s/);
  await page.click('.side button:text("Ask about it")');
  assert.deepEqual((await calls(page, 'pick_up')).map(c => c[1]), [{ id: 'heard', how: 'ask-about' }]);
  await page.screenshot({ path: `${SHOTS}/app-session-recording.png` });
});

// each word of the headline on one line: a word broken across lines gives its range two boxes
const brokenWords = page => page.locator('.sheet h3').evaluate(h => {
  const t = h.firstChild, out = [];
  for (const m of t.textContent.matchAll(/\S+/g)) {
    const r = document.createRange();
    r.setStart(t, m.index); r.setEnd(t, m.index + m[0].length);
    // a word wider than the line (a long file name) may break; one that would fit may not
    const rects = [...r.getClientRects()], w = rects.reduce((a, x) => a + x.width, 0);
    if (rects.length > 1 && w <= h.clientWidth) out.push(m[0]);
  }
  return out;
});
const zeroTracks = page => page.locator('.sheet').evaluate(e => getComputedStyle(e).gridTemplateColumns.split(' ').filter(v => parseFloat(v) === 0));

test('every kind lays out without empty tracks, its headline never broken inside a word, wide and narrow', async () => {
  const long = { ...DRAWN, title: 'A scout sketching the canyon at dusk with his ship resting on the ledge' };
  for (const width of [1440, 1200]) {
    const page = await open({ sheets: [long, CALL, JOB, HEARD, SHOP, ...SHEETS], viewport: { width, height: 900 } });
    for (const title of [long.title, CALL.title, JOB.title, HEARD.title, SHOP.title, SHEETS[0].title]) {
      await openKind(page, title);
      await page.waitForFunction(t => document.querySelector('.sheet h3').textContent === t, title);
      const kind = await page.getAttribute('.sheet', 'data-page');
      assert.deepEqual(await zeroTracks(page), [], `${kind} at ${width}`);
      assert.deepEqual(await brokenWords(page), [], `${kind} at ${width}`);
      const cols = await page.locator('.sheet').evaluate(e => getComputedStyle(e).gridTemplateColumns.split(' ').length);
      assert.equal(cols, width > 1300 && kind !== 'call' ? 2 : 1, `${kind} at ${width}: ${cols} columns`);
      await page.screenshot({ path: `${SHOTS}/app-kind-${kind}-${width}.png` });
    }
    await page.close();
  }
});

test('the typed page gives each later question its time; a picture has Delete under its actions; a short line still has a wave', async () => {
  const t0 = now - 600;
  const typed = { ...SHEETS[0], created: now - 60, asked_at: [t0, now - 120] };
  const page = await open({ sheets: [typed, DRAWN, CALL] });
  const hm = t => new Date(t * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
  assert.deepEqual(await page.locator('.sheet .turn > time').allInnerTexts(), [hm(t0), hm(now - 120)]);
  assert.equal(await page.locator('.sheet-h #delete').count(), 1);
  await openKind(page, DRAWN.title);
  assert.equal(await page.locator('.sheet-h #delete').count(), 0);
  assert.equal(await page.locator('.side .row2 + .row2 #delete, .side .row2 #delete').count(), 1, 'Delete under the actions');
  await page.click('#delete');
  assert.ok(await page.locator('.confirm').isVisible());
  await page.click('#keep');
  await openKind(page, CALL.title);
  assert.equal(await page.locator('.sheet-h #delete').count(), 1, 'back in the head for the others');
  const d = await page.locator('.dlog .ln').first().locator('.len path').getAttribute('d');
  assert.ok((d.match(/Q/g) || []).length >= 2, d);
});

test('search finds what was said in a call and what a drawing was given; untrusted text stays text in every kind', async () => {
  const evil = '<img src=x onerror="window.pwned=1">';
  const sheets = [
    { ...CALL, calls: [{ ...CALL.calls[0], turns: [{ ...CALL.calls[0].turns[2], text: `${CALL.calls[0].turns[2].said} ${evil}` }, { ...CALL.calls[0].turns[1], text: evil }] }] },
    { ...JOB, steps: [{ ...JOB.steps[0], text: evil }], attached: [{ ...JOB.attached[0], name: evil, from: evil }] },
    { ...DRAWN, drawn: { ...DRAWN.drawn, prompt: evil, path: evil } },
    { ...HEARD, text: evil, recording: { ...HEARD.recording, parts: [{ at_ms: 0, text: evil }] } },
  ];
  const page = await open({ sheets });
  for (const title of sheets.map(s => s.title)) {
    await openKind(page, title);
    await page.waitForTimeout(50);
    assert.equal(await page.locator('.app img[src="x"]').count(), 0, title);
  }
  assert.equal(await page.evaluate(() => window.pwned), undefined);
  await page.fill('#search', 'second line with its own');
  assert.deepEqual(await page.locator('.sessions .row .t').allInnerTexts(), [CALL.title]);
  await page.fill('#search', 'onerror');
  assert.equal(await page.locator('.sessions .row').count(), 4);
});

/* the shell: a rail of pages, each one a hash */
test('rail routes by hash', async () => {
  const page = await open({ hash: '' });
  assert.equal(await page.evaluate(() => document.body.dataset.view), 'today', 'Today by default');
  assert.equal(await page.locator('.rail .nav[aria-current="page"]').getAttribute('data-page'), 'today');
  for (const key of ['sessions', 'pictures', 'computer', 'models', 'roles', 'settings', 'today']) {
    await page.evaluate(k => { location.hash = k; }, key);
    await page.waitForFunction(k => document.body.dataset.view === k, key);
    assert.equal(await page.locator('.rail .nav[aria-current="page"]').getAttribute('data-page'), key);
    assert.equal(await page.locator('.page:visible').count(), 1, key);
    if (key === 'computer') assert.ok(await page.locator('.machine .vitals').isVisible(), key);
    if (key === 'roles') assert.ok(await page.locator('.roles-page #board-app').isVisible(), key);
    if (key === 'settings') assert.ok(await page.locator('.settings-page .tab[data-tab="general"]').isVisible(), key);
    if (key === 'models') assert.ok(await page.locator('.crew-page .crew').isVisible(), key);
  }
  await page.click('.rail [data-page="pictures"]');
  await page.waitForFunction(() => location.hash === '#pictures' && document.body.dataset.view === 'pictures');
  await page.evaluate(() => { location.hash = 'nowhere'; });
  await page.waitForFunction(() => document.body.dataset.view === 'today');
});

test('Today stands by, lists today, and says what the machine holds, linking to This computer', async () => {
  const page = await open({ hash: '' });
  assert.equal(await page.locator('.today h2.echo').innerText(), 'Standing by.');
  assert.ok(await page.locator('.today .hero img').isVisible());
  assert.equal(await page.locator('.today .hero img').getAttribute('style'), null, 'no inline style');
  const today = new Date(); today.setHours(0, 0, 0, 0);
  const todays = SHEETS.filter(s => s.created * 1000 >= today.getTime()).map(s => s.title);
  assert.deepEqual(await page.locator('.today-list .row .t').allInnerTexts(), todays);
  assert.equal(await page.locator('.today button:text("Ask"), .today button:text("Draw")').count(), 0, 'jobs start from the panel');
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), NOW);
  await page.waitForSelector('.today .summary:not([hidden])');
  assert.equal(await page.locator('.today .summary').innerText(), 'Graphics card 1.2 of 4.0 GB, 2 models in memory');
  await page.screenshot({ path: `${SHOTS}/app-today.png` });
  await page.locator('.today-list .row').first().click();
  await page.waitForFunction(() => document.body.dataset.view === 'sessions');
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), todays[0]);
  await page.click('.rail [data-page="today"]');
  await page.click('.today .summary a');
  await page.waitForFunction(() => document.body.dataset.view === 'computer');
});

test('Today rows show the face, the model and the seconds; the strip holds at most 4 pictures', async () => {
  const more = [1, 2, 3, 4].map(i => ({ id: `p${i}`, kind: 'draw', title: `pic ${i}`, created: now - 10 * i, prompt: 'x', seed: i, took_ms: 38000, turns: [], text: '', files: ['picture.png'] }));
  const page = await open({ hash: '' });
  const ask = page.locator('.today-list .row', { hasText: 'Why is the sky orange' });
  assert.equal(await ask.locator('small').innerText(), 'MiniCPM5, 4 s');
  assert.equal(await ask.locator('i.crew').count(), 1);
  await page.evaluate(m => { window.__more = m; }, more);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await page.waitForSelector('.strip .pic');
  assert.equal(await page.locator('.strip .pic').count(), 4);
  assert.equal(await page.locator('.today-list .row:has(.t:text("pic 1")) small').innerText(), 'Picture, 38 s');
});

test('Today shows the latest 4 rows, a plain fallback for an unknown kind, and no free card without memory', async () => {
  const more = [1, 2, 3, 4, 5].map(i => ({ id: `r${i}`, kind: i === 1 ? 'mystery' : 'speak', title: i === 1 ? '' : `said ${i}`, created: now - 5 * i, prompt: '', seed: i, took_ms: 2000, turns: [], text: '', files: [] }));
  const page = await open({ hash: '' });
  await page.evaluate(m => { window.__more = m; }, more);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await page.waitForSelector('.today-list .row');
  await page.waitForFunction(() => document.querySelectorAll('.today-list .row').length === 4 && document.querySelector('.today-list .t')?.textContent === 'Session');
  assert.equal(await page.locator('.today-list .row').first().locator('small').innerText(), 'Session, 2 s');
  assert.equal(await page.locator('.today-list li:nth-child(2) small').innerText(), 'Said, 2 s', 'a row with no model names the kind');
  assert.equal(await page.locator('.aboard .cr.fr').count(), 0, 'no memory picture, no free room');
});

test('Today lists who is aboard as the cargo hold: a row each with its face and Unload or Stop, and the free room', async () => {
  const page = await open({ hash: '' });
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), NOW);
  const cohere = page.locator('.aboard .cargo[data-hold="ram"] .cr[data-id="cohere-transcribe"]');
  await cohere.waitFor();
  assert.match(await cohere.innerText(), /Cohere Transcribe\s*Writes down speech[\s\S]*620 MB/);
  assert.equal(await cohere.locator('.lane i.crew').count(), 0, 'its face beside the bar');
  assert.equal(await cohere.locator(':scope > i.crew').count(), 1);
  const mini = page.locator('.aboard .cargo[data-hold="gpu"] .cr[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"]');
  assert.match(await mini.innerText(), /Loading, 42%/);
  assert.equal(await mini.locator('button.act').getAttribute('aria-label'), 'Stop', 'a loading model says Stop');
  assert.equal(await cohere.locator('button.act').getAttribute('aria-label'), 'Unload');
  assert.match(await page.locator('.aboard .cargo[data-hold="gpu"] .cr.fr').innerText(), /Free\s*about 492 MB once MiniCPM5 is in\s*2\.8 GB/);
  assert.equal(await page.locator('.rail [data-page="models"] .n').innerText(), String(MODELS.length));
  await cohere.locator('button.act').click();
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: 'cohere-transcribe' }]);
  // nothing loading: the free room names only what fits (2.8 GB: LFM3, not Huge-400B)
  await page.evaluate(n => window.__now.onmessage({ ...n, running: [n.running[1]] }), NOW);
  await page.waitForFunction(() => document.querySelector('.aboard .cargo[data-hold="gpu"] .cr.fr .top b span')?.textContent === 'room for LFM3');
  assert.doesNotMatch(await page.locator('.aboard').innerText(), /Huge/);
  await page.screenshot({ path: `${SHOTS}/app-today-aboard.png` });
});

test('sessions group by day, each row with its kind, model, face and time', async () => {
  const noon = new Date(); noon.setHours(12, 0, 0, 0);
  const t = noon.getTime() / 1000, D = 86400;
  const old = new Date((t - 9 * D) * 1000).toLocaleDateString('en-GB', { day: 'numeric', month: 'long' });
  const sheets = [
    { ...SHEETS[0], id: '1', created: t },
    { ...SHEETS[0], id: '2', title: 'Asked my own model', model: 'my-own-model', created: t - 60 },
    { ...SHEETS[1], id: '3', created: t - D },
    { ...SHEETS[2], id: '4', created: t - 9 * D },
  ];
  const page = await open({ sheets });
  assert.deepEqual(await page.locator('.sessions .day').allInnerTexts(), ['Today', 'Yesterday', old]);
  const first = page.locator('.sessions .row').first();
  assert.equal(await first.locator('time').innerText(), '12:00');
  assert.equal(await first.locator('small').innerText(), 'MiniCPM5, 2 questions');
  assert.match(await first.locator('.fb .crew').evaluate(e => e.style.getPropertyValue('--c')), /face-minicpm5\.webp/);
  assert.equal(await first.locator('.fb .k svg.ic').count(), 1, 'the kind, as a tile on the face');
  const own = page.locator('.sessions .row').nth(1);
  assert.match(await own.locator('.fb .crew').evaluate(e => e.style.getPropertyValue('--c')), /art\/set\/[a-z0-9-]+-face\.webp/, 'a model not in the crew gets a face from the set');
  assert.equal(await own.locator('.fb svg.wing').count(), 0);
  assert.equal(await own.locator('small').innerText(), 'my-own, 2 questions');
  const drew = page.locator('.sessions .row').nth(2);
  assert.match(await drew.locator('.fb .crew').evaluate(e => e.style.getPropertyValue('--c')), /face-flux\.webp/, 'drawings get FLUX');
  assert.equal(await drew.locator('small').innerText(), 'FLUX, picture, 41 s');
  assert.equal(await page.locator('.sessions .row').nth(3).locator('small').innerText(), 'Cohere Transcribe, written out');
  assert.equal(await page.locator('.sessions [role="group"]').count(), 3);
  await page.screenshot({ path: `${SHOTS}/app-sessions.png` });
});

test('search filters sessions', async () => {
  const page = await open();
  await page.fill('#search', 'KETTLE');
  assert.deepEqual(await page.locator('.sessions .row .t').allInnerTexts(), [SHEETS[3].title]);
  assert.equal(await page.locator('.sessions .row').first().getAttribute('tabindex'), '0', 'the open one is hidden; Tab still reaches the list');
  await page.fill('#search', 'ship on friday');
  assert.deepEqual(await page.locator('.sessions .row .t').allInnerTexts(), [SHEETS[2].title], 'what was written down');
  await page.fill('#search', 'at noon');
  assert.deepEqual(await page.locator('.sessions .row .t').allInnerTexts(), [SHEETS[0].title], 'a later turn');
  await page.fill('#search', 'zebra');
  assert.equal(await page.locator('.sessions .row').count(), 0);
  assert.ok(await page.locator('.sessions-page .none').isVisible());
  await page.fill('#search', '');
  assert.equal(await page.locator('.sessions .row').count(), SHEETS.length);
});

test('pictures grid shows drawn sheets, and the photos asked about', async () => {
  const photo = { ...SHEETS[0], id: 'ph', title: 'Can I park here on Saturday?', model: 'qwen3.6-35b', files: ['photo.jpg', 'notes.txt'] };
  const page = await open({ sheets: [photo, ...SHEETS], hash: '#pictures' });
  await page.waitForFunction(() => document.querySelectorAll('.pics .pic-t img[src^="data:"]').length === 2);
  assert.deepEqual(await page.locator('.pics .pic-t b').allInnerTexts(), [photo.title, SHEETS[1].title]);
  assert.equal(await page.locator('.pictures-page .count').innerText(), '2, all on this computer');
  await page.click('.seg button:text("Wilco drew")');
  assert.deepEqual(await page.locator('.pics .pic-t b').allInnerTexts(), [SHEETS[1].title]);
  assert.equal(await page.locator('.pictures-page .seg button[aria-pressed="true"]').innerText(), 'Wilco drew');
  await page.click('.seg button:text("You asked about")');
  assert.deepEqual(await page.locator('.pics .pic-t b').allInnerTexts(), [photo.title]);
  assert.match(await page.locator('.pics .pic-t .crew').evaluate(e => e.style.getPropertyValue('--c')), /face-qwen36/);
  await page.click('.seg button:text("All")');
  await page.screenshot({ path: `${SHOTS}/app-pictures.png` });
  await page.locator('.pics .pic-t').nth(1).click();
  await page.waitForFunction(() => document.body.dataset.view === 'sessions');
  assert.equal(await page.locator('.sessions [aria-selected="true"] .t').innerText(), SHEETS[1].title);
});

test('long titles ellipsize', async () => {
  const long = 'A very long question about the sky and the sea and the mountains '.repeat(6).trim();
  const sheets = [{ ...SHEETS[0], title: long, model: 'MiniCPM5-15B-A2.5B-with-a-very-long-name-Q4_K_M' }, { ...SHEETS[1], title: long }];
  const page = await open({ sheets });
  const row = page.locator('.sessions .row').first();
  const t = await row.locator('.t').evaluate(e => ({ cut: e.scrollWidth > e.clientWidth, h: e.closest('.row').getBoundingClientRect().height, ov: getComputedStyle(e).textOverflow }));
  assert.ok(t.cut && t.ov === 'ellipsis' && t.h <= 56, JSON.stringify(t));
  assert.ok(await row.locator('time').isVisible(), 'the time stays in view');
  await page.click('.rail [data-page="pictures"]');
  await page.waitForSelector('.pics .pic-t b');
  const b = await page.locator('.pics .pic-t b').first().evaluate(e => ({ cut: e.scrollWidth > e.clientWidth, ov: getComputedStyle(e).textOverflow }));
  assert.ok(b.cut && b.ov === 'ellipsis', JSON.stringify(b));
  await page.click('.seg button:text("You asked about")');
  assert.equal(await page.locator('.pictures-page .empty').innerText(), 'No pictures here. Try All.');
});

test('the same day a year apart is two days, the older one with its year', async () => {
  const a = new Date(); a.setHours(12, 0, 0, 0); a.setDate(a.getDate() - 30);
  const b = new Date(a); b.setFullYear(a.getFullYear() - 1);
  const label = d => d.toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: d.getFullYear() === new Date().getFullYear() ? undefined : 'numeric' });
  const sheets = [{ ...SHEETS[0], id: 'n', created: a.getTime() / 1000 }, { ...SHEETS[0], id: 'o', created: b.getTime() / 1000 }];
  const page = await open({ sheets });
  assert.deepEqual(await page.locator('.sessions .day').allInnerTexts(), [label(a), label(b)]);
  assert.match(label(b), /\d{4}$/);
});

/* Models: the crew, the bay, the dossier */
const CREW_MODELS = [
  ...MODELS,
  { id: 'qwen3.6-35b-a3b-IQ4_XS', size: 17.9 * GB, roles: ['talk-careful', 'see'], state: { kind: 'Unloaded' }, inputs: ['image'], context: 32768, fit: 'Slower', can: { talk: true, see: true },
    facts: { maker: 'Qwen', languages: [], languages_said: null, tools: true, tools_from: 'model card', thinks: true, talks: true, sees: true, hears: false, speaks: false,
      context: 262144, params: '35B-A3B', quant: 'IQ4_XS', licence: 'Apache 2.0', good_at: 'Careful reasoning, code and agents; reads pictures', card: 'https://huggingface.co/Qwen/Qwen3.6-35B-A3B' } },
  { id: 'kokoro-82m', size: 0.3 * GB, roles: ['voice'], state: { kind: 'Unloaded' }, inputs: [], context: 0, fit: 'Fast', can: { voice: true } },
];
// two models aboard, 1 GB and 3 GB of a 4 GB card
const AFULL = {
  ...NOW, line: { state: 'Ready', detail: '', level: 'rest', text: 'Ready' }, using: [], missing: [],
  running: [
    { kind: 'model', id: 'LFM3-1.7B-Q8_0', name: 'LFM3', state: 'Ready', progress: null, text: 'Ready', gpu: 1 * GB, ram: 0.2 * GB, act: null },
    { kind: 'model', id: 'MiniCPM5-15B-A2.5B-Q4_K_M', name: 'MiniCPM5', state: 'Ready', progress: null, text: 'Ready', gpu: 3 * GB, ram: 6 * GB, act: null },
  ],
  memory: { ram_used: 12.4 * GB, ram_total: 31 * GB, gpu_used: 4 * GB, gpu_total: 4 * GB },
};
// the dossier's facts block as [label, value] pairs
const facts = d => d.locator('.can .fact').evaluateAll(r => r.map(x => [x.querySelector('b').textContent, x.querySelector('span').textContent]));
async function crew(page, n) {
  await page.waitForFunction(() => window.__now);
  if (n) await page.evaluate(n => window.__now.onmessage(n), n);
  await page.waitForSelector('.crew .member');
}

test('bay sizes blocks by bytes', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  await page.waitForSelector('.crew-page .bay .hold.card .blk[data-id="LFM3-1.7B-Q8_0"]');
  const w = await page.locator('.crew-page .bay .hold.card').evaluate(h => {
    const W = h.clientWidth;
    return [...h.querySelectorAll('.blk[data-id]')].map(b => [b.dataset.id, Math.round(100 * b.getBoundingClientRect().width / W)]);
  });
  assert.equal(w.length, 2, JSON.stringify(w));
  assert.ok(Math.abs(w[0][1] - 25) <= 1 && Math.abs(w[1][1] - 75) <= 1, JSON.stringify(w));
  assert.match(await page.locator('.crew-page .bay .hold.card .blk[data-id="LFM3-1.7B-Q8_0"]').innerText(), /LFM3/);
  assert.match(await page.locator('.crew-page .bay .hold.card .blk[data-id="LFM3-1.7B-Q8_0"] .face').evaluate(e => e.src), /face-lfm3\.webp/);
  // memory: other apps are what is used beyond the models, hatched
  const other = await page.locator('.crew-page .bay .hold.mem .blk.other').evaluate(e => e.title);
  assert.equal(other, 'Other apps, 6.2 GB');
  assert.match(await page.locator('.crew-page .bay .hl').first().innerText(), /Graphics card\s*4.0 of 4.0 GB/);
  // too thin to carry its own name: named on the tick line under the hold
  assert.equal(await page.locator('.crew-page .bay .hold.mem + .tiny').innerText(), 'LFM3 205 MB');
  assert.ok(await page.locator('.crew-page .bay .hold.card + .tiny').isHidden(), 'the card has none too thin');
  await page.screenshot({ path: `${SHOTS}/app-crew.png` });
});

test('a loading model fills its block in red as it comes aboard', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, { ...AFULL, running: [{ ...AFULL.running[1], state: 'Loading', progress: 0.42, gpu: 1 * GB, ram: 0 }] });
  const card = page.locator('.crew-page .bay .hold.card');
  const blk = card.locator('.blk.loading[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"]');
  assert.match(await blk.innerText(), /Loading 42%/);
  assert.equal(await blk.evaluate(e => getComputedStyle(e).backgroundColor), 'rgb(224, 72, 61)', 'what is in, solid red');
  assert.equal(await blk.evaluate(e => getComputedStyle(e).animationName), 'stream');
  // the rest still to come, dashed after it: 1 GB is 42%, so about 1.4 GB more
  const ghost = card.locator('.blk.ghost[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"]');
  assert.equal(await ghost.evaluate(e => e.title), '1.4 GB still to come');
  assert.equal(await ghost.evaluate(e => e.previousElementSibling === document.querySelector('.crew-page .hold.card .blk.loading')), true);
  // the same blocks follow the picture: wider as it comes in
  const node = await blk.elementHandle();
  await page.evaluate(n => window.__now.onmessage(n), { ...AFULL, running: [{ ...AFULL.running[1], state: 'Loading', progress: 0.8, gpu: 2 * GB, ram: 0 }] });
  await page.waitForFunction(() => document.querySelector('.crew-page .hold.card .blk.loading').textContent.includes('80%'));
  assert.ok(await node.evaluate(e => e.isConnected), 'the same block, not a new one');
  assert.equal(await ghost.evaluate(e => e.title), '512 MB still to come');
});

test('bay without a card says so', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, { ...AFULL, memory: { ram_used: 12.4 * GB, ram_total: 31 * GB, gpu_used: null, gpu_total: null } });
  await page.waitForSelector('.crew-page .bay:has-text("No graphics card found")');
  assert.equal(await page.locator('.crew-page .bay .hold.card').count(), 0);
  const bay = await page.locator('.crew-page .bay').innerText();
  assert.doesNotMatch(bay, /NaN|undefined/);
  assert.match(bay, /Memory\s*12.4 of 31.0 GB/);
  assert.equal(await page.locator('.crew-page .bay .hold.mem .blk[data-id]').count(), 2);
});

test('the Library: a portrait card each, what it does, its size and its fit; live ones red', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  assert.match(await page.locator('.rail [data-page="models"]').innerText(), /^Library\s*\d*$/);
  assert.equal(await page.locator('#crew-h').innerText(), 'Library');
  const ids = await page.locator('.crew .member').evaluateAll(es => es.map(e => [e.dataset.id, e.dataset.state]));
  assert.deepEqual(ids, [['LFM3-1.7B-Q8_0', 'in-memory'], ['MiniCPM5-15B-A2.5B-Q4_K_M', 'in-memory'], ['Huge-400B', 'asleep'], ['qwen3.6-35b-a3b-IQ4_XS', 'asleep'], ['kokoro-82m', 'asleep']]);
  const q = page.locator('.member[data-id="qwen3.6-35b-a3b-IQ4_XS"]');
  assert.equal(await q.locator('h3').innerText(), 'Qwen3.6');
  assert.equal(await q.locator('.file').innerText(), '35b-a3b, IQ4_XS, 17.9 GB');
  assert.equal(await page.locator('.member[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"] .file').innerText(), '15B-A2.5B, Q4_K_M, 9.1 GB');
  assert.equal(await q.locator('h3').evaluate(e => getComputedStyle(e).fontStretch), '125%');
  assert.equal(await q.locator('.who').innerText(), 'The old sheriff. Slow, careful, misses nothing.');
  assert.equal(await q.locator('.roles').innerText(), 'Careful, Reads pictures');
  assert.equal(await q.locator('.state').innerText(), 'Asleep');
  assert.equal(await q.locator('.does').innerText(), 'Talks, Sees');
  assert.equal(await q.locator('.fitrow').innerText(), 'Runs, split with memory');
  assert.equal(await q.locator('.state').evaluate(e => getComputedStyle(e).color) === 'rgb(224, 72, 61)', false, 'asleep is not red');
  const lit = page.locator('.member[data-id="LFM3-1.7B-Q8_0"]');
  assert.equal(await lit.locator('.state').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'in memory is red');
  assert.equal(await lit.evaluate(e => getComputedStyle(e).borderTopColor), 'rgb(224, 72, 61)');
  assert.notEqual(await q.evaluate(e => getComputedStyle(e).borderTopColor), 'rgb(224, 72, 61)');
  assert.match(await page.locator('.member[data-id="Huge-400B"] .por i').evaluate(e => e.style.getPropertyValue('--pic')), /art\/set\/shopkeeper-portrait\.webp/);
  assert.match(await q.locator('.por i').evaluate(e => e.style.getPropertyValue('--pic')), /crew-qwen36\.webp/);
  assert.equal(await lit.locator('.fitrow').innerText(), 'Runs on the graphics card');
  assert.equal(await lit.locator('.does').innerText(), 'Talks');
  assert.equal(await page.locator('.member[data-id="Huge-400B"] .roles').innerText(), 'No job yet');
  assert.equal(await page.locator('.crew-page header .muted').innerText(), '5 on this computer, 229.1 GB on disk');
  await page.mouse.move(0, 0);
  await page.screenshot({ path: `${SHOTS}/app-library.png` });
  // Wake loads an asleep one; the ones aboard have no Wake
  assert.ok(await page.locator('.member[data-id="LFM3-1.7B-Q8_0"] button:text("Wake")').isHidden());
  await q.hover();
  await q.locator('button:text("Wake")').click();
  assert.deepEqual((await calls(page, 'load')).map(c => c[1]), [{ id: 'qwen3.6-35b-a3b-IQ4_XS' }]);
  // filters by job, and search by id
  assert.deepEqual(await page.locator('.crew-page .tools .seg button').allInnerTexts(), ['All', 'Talk', 'See', 'Hear', 'Speak', 'Draw']);
  await page.click('.crew-page .tools .seg button:text("See")');
  assert.deepEqual(await page.locator('.crew .member').evaluateAll(es => es.map(e => e.dataset.id)), ['qwen3.6-35b-a3b-IQ4_XS']);
  await page.click('.crew-page .tools .seg button:text("Speak")');
  assert.deepEqual(await page.locator('.crew .member').evaluateAll(es => es.map(e => e.dataset.id)), ['kokoro-82m']);
  await page.click('.crew-page .tools .seg button:text("All")');
  await page.fill('#crew-search', 'minicpm');
  assert.deepEqual(await page.locator('.crew .member').evaluateAll(es => es.map(e => e.dataset.id)), ['MiniCPM5-15B-A2.5B-Q4_K_M']);
});

test('where Draw is off the Library has no Draw filter and lists no drawing model', async () => {
  const flux = { id: 'flux3-klein', size: 5.9 * GB, roles: ['draw'], state: { kind: 'Unloaded' }, inputs: [], context: 0, fit: 'Fast', can: {} };
  const shown = async can => {
    const page = await open({ hash: '#models', models: [...CREW_MODELS, flux], replies: can ? { can } : {} });
    await crew(page, AFULL);
    return [await page.locator('[data-kind="draw"]').isVisible(), await page.locator('.crew .member[data-id="flux3-klein"]').count()];
  };
  assert.deepEqual(await shown({ draw: 'Draw is not on Linux ARM yet.' }), [false, 0]);
  assert.deepEqual(await shown(null), [true, 1]);
});

test('Library review: looks kept when unreadable, size always shown, bars follow the fit word', async () => {
  const tiny = { id: 'tiny-but-too-big', size: 1 * GB, roles: [], state: { kind: 'Unloaded' }, inputs: [], context: 0, fit: 'TooBig', can: {} };
  const page = await open({ hash: '#models', models: [...CREW_MODELS, tiny], replies: { looks: { 'Huge-400B': { name: 'Big Iron' } } } });
  await crew(page, AFULL);
  assert.equal(await page.locator('.member[data-id="Huge-400B"] h3').innerText(), 'Big Iron');
  await page.evaluate(() => { window.__replies = { looks: { error: 'boom' } }; window.dispatchEvent(new Event('focus')); });
  await page.waitForTimeout(300);
  assert.equal(await page.locator('.member[data-id="Huge-400B"] h3').innerText(), 'Big Iron', 'an unreadable reply keeps the old looks');
  const file = page.locator('.member[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"] .file');
  assert.match(await file.innerText(), /9\.1 GB$/);
  assert.equal(await file.locator('.size').evaluate(e => e.getClientRects().length), 1, '9.1 GB never splits');
  assert.equal(await file.evaluate(e => e.scrollWidth <= e.clientWidth + 1 && e.scrollHeight <= e.clientHeight + 1), true, 'the size is not cut');
  const bars = await page.locator('.member[data-id="tiny-but-too-big"] .fitrow .tb i').evaluateAll(es => es.map(e => e.style.getPropertyValue('--w')));
  assert.deepEqual(bars, ['100%', '100%'], 'the word says too big, so the bars are full');
});

test('clicking a portrait opens make it yours; save renames, refaces and rewrites the line', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  const sheet = page.locator('.look-edit');
  assert.equal(await sheet.isVisible(), true);
  assert.equal(await page.locator('#dossier-h').isVisible(), false, 'the card click does not open the dossier');
  assert.equal(await sheet.locator('#look-h').innerText(), 'Make it yours');
  assert.equal(await sheet.locator('.cats button').count(), 7);
  assert.equal(await sheet.locator('.cats button').first().getAttribute('aria-pressed'), 'true');
  assert.equal(await sheet.locator('.cats button').first().innerText(), 'Townsfolk');
  assert.equal(await sheet.locator('.faces button[data-face]').count(), 17);
  assert.equal(await sheet.locator('.back').isHidden(), true, 'no look yet: nothing to go back to');
  await sheet.locator('.cats button:text("Animals")').click();
  await sheet.locator('[data-face="crow"]').click();
  await page.mouse.move(0, 0);
  await page.screenshot({ path: `${SHOTS}/app-look-edit.png` });
  assert.equal(await sheet.locator('[data-face="crow"]').getAttribute('aria-pressed'), 'true');
  await page.fill('#look-name', 'Big Iron');
  await page.fill('#look-line', 'Hauls the heavy freight.');
  await page.evaluate(() => { window.__replies = { looks: { 'Huge-400B': { name: 'Big Iron', face: 'crow', line: 'Hauls the heavy freight.' } } }; });
  await sheet.locator('.save').click();
  assert.deepEqual((await calls(page, 'set_look')).map(c => c[1]), [{ id: 'Huge-400B', look: { name: 'Big Iron', face: 'crow', line: 'Hauls the heavy freight.' } }]);
  await sheet.waitFor({ state: 'hidden' });
  const card = page.locator('.member[data-id="Huge-400B"]');
  await page.waitForFunction(() => document.querySelector('.member[data-id="Huge-400B"] h3').textContent === 'Big Iron');
  assert.equal(await card.locator('.who').innerText(), 'Hauls the heavy freight.');
  assert.match(await card.locator('.por i').evaluate(e => e.style.getPropertyValue('--pic')), /art\/set\/crow-portrait\.webp/);
});

test('an untouched field keeps following the default', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  await page.fill('#look-name', 'Big Iron');
  await page.locator('.look-edit .save').click();
  assert.deepEqual((await calls(page, 'set_look')).map(c => c[1]), [{ id: 'Huge-400B', look: { name: 'Big Iron' } }]);
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  await page.fill('#look-name', '');
  await page.locator('.look-edit .save').click();
  assert.deepEqual((await calls(page, 'set_look')).at(-1)[1], { id: 'Huge-400B', look: null });
});

test('back to the original shows only for an own look and clears it', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS, replies: { looks: { 'Huge-400B': { name: 'Big Iron' } } } });
  await crew(page, AFULL);
  await page.locator('.member[data-id="LFM3-1.7B-Q8_0"] .por').click();
  assert.equal(await page.locator('.look-edit .back').isHidden(), true);
  await page.keyboard.press('Escape');
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  assert.equal(await page.locator('.look-edit .back').isVisible(), true);
  assert.equal(await page.locator('#look-name').inputValue(), 'Big Iron');
  await page.evaluate(() => { window.__replies = { looks: {} }; });
  await page.locator('.look-edit .back').click();
  assert.deepEqual((await calls(page, 'set_look')).map(c => c[1]), [{ id: 'Huge-400B', look: null }]);
  await page.waitForFunction(() => document.querySelector('.member[data-id="Huge-400B"] h3').textContent === 'Huge-400B');
  assert.match(await page.locator('.member[data-id="Huge-400B"] .por i').evaluate(e => e.style.getPropertyValue('--pic')), /shopkeeper-portrait\.webp/);
});

test('a refused save says why and keeps the sheet', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS, replies: { set_look: { error: 'A name can be up to 40 characters.' } } });
  await crew(page, AFULL);
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  await page.fill('#look-name', 'Big Iron');
  await page.locator('.look-edit .save').click();
  await page.waitForFunction(() => document.querySelector('.look-edit .said').textContent.includes('up to 40'));
  assert.equal(await page.locator('.look-edit').isVisible(), true);
});

test('a hostile saved name stays text', async () => {
  const bad = '<img src=x onerror=window.__x=1>';
  const page = await open({ hash: '#models', models: CREW_MODELS, replies: { looks: { 'Huge-400B': { name: bad } } } });
  await crew(page, AFULL);
  assert.equal(await page.locator('.member[data-id="Huge-400B"] h3').innerText(), bad);
  assert.equal(await page.locator('.member[data-id="Huge-400B"] h3 img').count(), 0);
  assert.equal(await page.evaluate(() => window.__x), undefined);
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  assert.equal(await page.locator('#look-name').inputValue(), bad);
  assert.equal(await page.locator('.look-edit img[src="x"]').count(), 0);
});

test('Esc closes make it yours and focus returns to the portrait; the dossier portrait opens it too', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  const por = page.locator('.member[data-id="Huge-400B"] .por');
  await por.click();
  await page.locator('.look-edit').waitFor();
  await page.keyboard.press('Escape');
  await page.locator('.look-edit').waitFor({ state: 'hidden' });
  assert.equal(await por.evaluate(e => e === document.activeElement), true);
  await page.locator('.look-edit .close').isHidden();
  await page.goto(url + '#models/Huge-400B');
  await page.waitForSelector('.dossier-page .big:not(.none)');
  await page.locator('.dossier-page .big').click();
  assert.equal(await page.locator('.look-edit').isVisible(), true);
  await page.locator('.look-edit .close').click();
  assert.equal(await page.locator('.look-edit').isHidden(), true);
});

test('make it yours: focus lands on the redrawn portrait after a save, Tab stays inside, Enter saves', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  const sheet = page.locator('.look-edit');
  assert.equal(await sheet.getAttribute('aria-modal'), 'true');
  assert.equal(await page.locator('.look-scrim').isVisible(), true);
  for (let i = 0; i < 40; i++) {
    await page.keyboard.press(i % 2 ? 'Tab' : 'Shift+Tab');
    assert.equal(await page.evaluate(() => !!document.activeElement.closest('.look-edit')), true, `Tab ${i} stays inside`);
  }
  await page.fill('#look-name', 'Big Iron');
  await page.evaluate(() => { window.__replies = { looks: { 'Huge-400B': { name: 'Big Iron' } } }; });
  await page.press('#look-name', 'Enter');
  await sheet.waitFor({ state: 'hidden' });
  assert.deepEqual((await calls(page, 'set_look')).map(c => c[1]), [{ id: 'Huge-400B', look: { name: 'Big Iron' } }]);
  assert.equal(await page.evaluate(() => document.activeElement === document.querySelector('.member[data-id="Huge-400B"] .por')), true, 'focus is on the new portrait');
  assert.equal(await page.locator('.look-scrim').isHidden(), true);
  await page.locator('.member[data-id="Huge-400B"] .por').click();
  await page.fill('#look-line', 'One line.');
  await page.press('#look-line', 'Enter');
  await sheet.waitFor({ state: 'hidden' });
  assert.deepEqual((await calls(page, 'set_look')).at(-1)[1], { id: 'Huge-400B', look: { name: 'Big Iron', line: 'One line.' } });
});

test('a known crew model can get its own crew face back', async () => {
  const q = 'qwen3.6-35b-a3b-IQ4_XS';
  const page = await open({ hash: '#models', models: CREW_MODELS, replies: { looks: { [q]: { face: 'crow' } } } });
  await crew(page, AFULL);
  await page.locator(`.member[data-id="${q}"] .por`).click();
  const first = page.locator('.look-edit .faces button').first();
  assert.equal(await first.getAttribute('data-crew'), '');
  assert.equal(await first.locator('img').getAttribute('alt'), 'Qwen3.6');
  assert.match(await first.locator('img').getAttribute('src'), /face-qwen36\.webp$/);
  assert.equal(await first.getAttribute('aria-pressed'), 'false');
  await first.click();
  assert.equal(await first.getAttribute('aria-pressed'), 'true');
  await page.evaluate(() => { window.__replies = { looks: {} }; });
  await page.locator('.look-edit .save').click();
  assert.deepEqual((await calls(page, 'set_look')).map(c => c[1]), [{ id: q, look: null }]);
  await page.waitForFunction(id => document.querySelector(`.member[data-id="${id}"] .por i`).style.getPropertyValue('--pic').includes('crew-qwen36'), q);
});

test('looks are read at start', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS, replies: { looks: { 'Huge-400B': { name: 'Big Iron' } } } });
  await page.waitForSelector('.member[data-id="Huge-400B"]');
  assert.equal(await page.locator('.member[data-id="Huge-400B"] h3').innerText(), 'Big Iron');
});

test('a hostile name stays text', async () => {
  const bad = '<img src=x onerror=alert(1)>';
  const page = await open({ hash: '#models', models: CREW_MODELS, replies: { looks: { 'Huge-400B': { name: bad, line: bad } } } });
  await page.waitForSelector('.member[data-id="Huge-400B"]');
  assert.equal(await page.locator('.member[data-id="Huge-400B"] h3').innerText(), bad);
  assert.equal(await page.locator('.member[data-id="Huge-400B"] img').count(), 0);
});

test('loading member scans, others don\'t', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, NOW);
  const m = page.locator('.member[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"]');
  await page.waitForSelector('.member[data-id="MiniCPM5-15B-A2.5B-Q4_K_M"][data-state="loading"]');
  assert.equal(await m.locator('.state').innerText(), 'Loading 42%');
  assert.equal(await page.locator('.crew .scan').count(), 1);
  assert.equal(await m.locator('.scan').count(), 1);
  assert.equal(await m.locator('.scan').evaluate(e => getComputedStyle(e, '::after').animationName), 'scan');
  assert.equal(await m.locator('.state').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  await page.screenshot({ path: `${SHOTS}/app-crew-loading.png` });
});

test('reduced motion: no scan animation', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await crew(page, NOW);
  await page.waitForSelector('.member[data-state="loading"] .scan');
  assert.equal(await page.locator('.scan').evaluate(e => getComputedStyle(e, '::after').animationName), 'none');
  assert.equal(await page.locator('.crew-page .bay .blk.loading').evaluate(e => getComputedStyle(e).animationName), 'none');
  assert.equal(await page.locator('.member[data-state="loading"] .state').innerText(), 'Loading 42%', 'the word still says it');
});

test('unknown model shows a face from the set', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, { ...AFULL, running: [...AFULL.running, { kind: 'model', id: 'Huge-400B', name: 'Huge', state: 'Ready', progress: null, text: 'Ready', gpu: 0, ram: 2 * GB, act: null }] });
  const m = page.locator('.member[data-id="Huge-400B"]');
  assert.equal(await m.locator('.por svg.wing').count(), 0);
  assert.match(await m.locator('.por i').evaluate(e => e.style.getPropertyValue('--pic')), /art\/set\/shopkeeper-portrait\.webp/);
  assert.equal(await m.locator('h3').innerText(), 'Huge-400B');
  assert.equal(await page.locator('.crew-page .bay .blk[data-id="Huge-400B"] svg.wing').count(), 0);
  assert.match(await page.locator('.crew-page .bay .blk[data-id="Huge-400B"] img').getAttribute('src'), /art\/set\/shopkeeper-face\.webp$/);
  await page.goto(url + '#models/Huge-400B');
  await page.waitForSelector('.dossier-page .big:not(.none)');
  assert.match(await page.locator('.dossier-page .big').evaluate(e => e.style.getPropertyValue('--pic')), /shopkeeper-portrait\.webp/);
  assert.equal(await page.locator('.dossier-page .mini .blk[data-id="Huge-400B"] svg.wing').count(), 0);
  assert.match(await page.locator('.dossier-page .mini .blk[data-id="Huge-400B"] img').getAttribute('src'), /art\/set\/shopkeeper-face\.webp$/);
});

test('test flight streams and shows measured speed', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  await page.locator('.member[data-id="qwen3.6-35b-a3b-IQ4_XS"]').hover();
  await page.locator('.member[data-id="qwen3.6-35b-a3b-IQ4_XS"] button:text("Details")').click();
  await page.waitForFunction(() => location.hash === '#models/qwen3.6-35b-a3b-IQ4_XS');
  await page.waitForSelector('.dossier-page h2.echo:text("qwen3.6-35b-a3b-IQ4_XS")');
  const d = page.locator('.dossier-page');
  assert.equal(await d.locator('h2.echo').innerText(), 'qwen3.6-35b-a3b-IQ4_XS');
  assert.equal(await d.locator('.who').first().innerText(), 'The old sheriff. Slow, careful, misses nothing.');
  assert.deepEqual(await facts(d), [
    ['Languages', 'Not listed on its card'],
    ['Can', 'Talk, think, see pictures, use tools'],
    ['Tools', 'Yes, says its model card'],
    ['Context', '262,144 tokens, runs with 32,768'],
    ['Size', '35B-A3B parameters, IQ4_XS, 17.9 GB on disk'],
    ['Licence', 'Apache 2.0'],
    ['Made by', 'Qwen'],
    ['Speed here', 'Not measured yet'],
  ]);
  assert.equal(await d.locator('.meta').first().innerText(), 'Careful reasoning, code and agents; reads pictures');
  assert.equal(await d.locator('#remove svg.ic').count(), 1, 'the trash icon');
  assert.deepEqual(await d.locator('.chips span').allInnerTexts(), ['Careful', 'Reads pictures']);
  // the room it would take, dashed in the mini bay: the card is full, so all of it in memory
  assert.equal(await d.locator('.mini .hold.card .blk.ghost').count(), 0);
  assert.equal(await d.locator('.mini .hold.mem .blk.ghost[data-id="qwen3.6-35b-a3b-IQ4_XS"]').evaluate(e => e.title), 'Qwen3.6, 17.9 GB it would take');
  await d.locator('button:text("Test flight")').click();
  assert.deepEqual((await calls(page, 'test_flight'))[0][1].id, 'qwen3.6-35b-a3b-IQ4_XS');
  await page.waitForTimeout(150);
  await page.evaluate(async () => { const c = window.__ch.test_flight; c.onmessage({ kind: 'Thinking' }); c.onmessage({ kind: 'Words', text: 'Wilco means ' }); await new Promise(r => setTimeout(r, 100)); c.onmessage({ kind: 'Words', text: '<b>will comply</b>.' }); });
  await page.waitForSelector('.flight[data-state="flying"] .st:text("Flying")');
  assert.equal(await d.locator('.flight .st').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'red while it streams');
  assert.equal(await d.locator('.flight .ans').innerText(), 'Wilco means <b>will comply</b>.');
  assert.equal(await d.locator('.flight .ans').evaluate(e => getComputedStyle(e, '::after').backgroundColor), 'rgb(224, 72, 61)', 'the red caret');
  assert.ok(await d.locator('#fly svg.ic').count(), 'Stop has its icon');
  // the live speed in red: pieces over the time since the first
  const live = await d.locator('.flight .read').innerText();
  assert.match(live, /^\d+\.\d\s*tokens a second\s*2 tokens\s*first word after 0\.\d s/, live);
  assert.equal(await d.locator('.flight .read b').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  await page.screenshot({ path: `${SHOTS}/app-dossier.png` });
  await page.evaluate(() => window.__ch.test_flight.onmessage({ kind: 'Done', tokens: 40, per_second: 21.4 }));
  await page.waitForSelector('.flight[data-state="done"]');
  assert.match(await d.locator('.flight .read').innerText(), /21\.4\s*tokens a second\s*40 tokens\s*first word after 0\.\d s\s*measured just now/);
  assert.ok(await d.locator('.flight .how').isVisible(), 'the method under the reading');
  assert.deepEqual((await facts(d)).at(-1), ['Speed here', '21.4 tokens a second'], 'the flight is remembered');
  assert.notEqual(await d.locator('.flight .read b').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'not red once landed');
  assert.ok(await d.locator('.acts3 .note:text("Testing wakes it; it sleeps again after ten quiet minutes.")').isVisible());
  await d.locator('button:text("Load now")').click();
  assert.deepEqual((await calls(page, 'load')).map(c => c[1]), [{ id: 'qwen3.6-35b-a3b-IQ4_XS' }]);
  // pressed, it waits for the model to move, through pictures that do not change it
  await page.evaluate(n => window.__now.onmessage(n), AFULL);
  assert.ok(await d.locator('#load-now').isDisabled());
  assert.equal(await d.locator('#load-now').innerText(), 'Loading…');
  await page.evaluate(n => window.__now.onmessage({ ...n, running: [...n.running, { kind: 'model', id: 'qwen3.6-35b-a3b-IQ4_XS', name: 'q', state: 'Loading', progress: 0.1, text: '', gpu: 0, ram: 2 ** 30, act: null }] }), AFULL);
  await page.waitForSelector('.dossier-page #unload:visible');
  await d.locator('a:text("Crew")').click();
  await page.waitForFunction(() => location.hash === '#models');
});

test('dossier_shows_uses_tools_after_flight', async () => {
  const page = await open({ hash: '#models/qwen3.6-35b-a3b-IQ4_XS', models: CREW_MODELS, replies: { tool_check: true } });
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), AFULL);
  const d = page.locator('.dossier-page');
  await d.locator('button:text("Test flight")').click();
  await page.waitForFunction(() => window.__ch?.test_flight);
  await page.evaluate(() => window.__ch.test_flight.onmessage({ kind: 'Words', text: 'Wilco means will comply.' }));
  assert.ok(await d.locator('.flight .uses').isHidden(), 'nothing said before it lands');
  assert.equal((await calls(page, 'tool_check')).length, 0, 'checked only after the flight');
  await page.evaluate(() => window.__ch.test_flight.onmessage({ kind: 'Done', tokens: 6, per_second: 20 }));
  await page.waitForSelector('.flight .uses:text("Uses tools: yes")');
  assert.deepEqual((await calls(page, 'tool_check')).map(c => c[1]), [{ id: 'qwen3.6-35b-a3b-IQ4_XS' }]);
  // under the measured speed
  const [read, uses] = await Promise.all(['.flight .read', '.flight .uses'].map(s => d.locator(s).boundingBox()));
  assert.ok(uses.y >= read.y + read.height, 'below the reading');
  // a model that cannot
  await page.evaluate(() => { window.__replies = { tool_check: false }; });
  await d.locator('button:text("Test flight")').click();
  await page.evaluate(() => window.__ch.test_flight.onmessage({ kind: 'Done', tokens: 6, per_second: 20 }));
  await page.waitForSelector('.flight .uses:text("Uses tools: no")');
  // a check that could not run says why
  await page.evaluate(() => { window.__replies = { tool_check: { error: 'Wait for the answer to end.' } }; });
  await d.locator('button:text("Test flight")').click();
  await page.evaluate(() => window.__ch.test_flight.onmessage({ kind: 'Done', tokens: 6, per_second: 20 }));
  await page.waitForSelector('.flight .uses:text("Could not check tools: Wait for the answer to end.")');
});

test('the tool check after a flight can be stopped', async () => {
  const page = await open({ hash: '#models/qwen3.6-35b-a3b-IQ4_XS', models: CREW_MODELS });
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), AFULL);
  // the check runs until Stop ends it, as the app's does
  await page.evaluate(() => { window.__replies = { tool_check: new Promise((_, no) => { window.__endCheck = () => no('Stopped.'); }) }; });
  const d = page.locator('.dossier-page');
  await d.locator('button:text("Test flight")').click();
  await page.waitForFunction(() => window.__ch?.test_flight);
  await page.evaluate(() => window.__ch.test_flight.onmessage({ kind: 'Done', tokens: 6, per_second: 20 }));
  await page.waitForSelector('.flight .uses:text("Checking tools…")');
  assert.equal(await d.locator('#fly').innerText(), 'Stop', 'Stop while the check runs');
  assert.ok(await d.locator('#fly svg.ic').count(), 'with its icon');
  await d.locator('#fly').click();
  assert.equal((await calls(page, 'stop')).length, 1);
  assert.equal((await calls(page, 'test_flight')).length, 1, 'Stop does not fly again');
  await page.evaluate(() => window.__endCheck());
  await page.waitForSelector('.flight .uses:text("Tool check stopped.")');
  assert.equal(await d.locator('#fly').innerText(), 'Test flight');
});

test('a dossier says what it can of a model it has no facts for, and the tool check wins over the card', async () => {
  const page = await open({ hash: '#models/Huge-400B', models: [...CREW_MODELS, { ...CREW_MODELS[3], id: 'gemma-4-E2B-it-Q4_0', tool_check: false,
    facts: { languages: ['English', 'Greek'], languages_said: null, tools: true, tools_from: 'chat template', thinks: false, talks: true, sees: true, hears: true, speaks: false,
      context: 131072, params: '4.6B', quant: 'Q4_0', licence: null, maker: null, good_at: null } }] });
  await page.addInitScript(() => localStorage.setItem('wilco.speed', JSON.stringify({ 'gemma-4-E2B-it-Q4_0': 38.26 })));
  await page.waitForSelector('.dossier-page h2.echo:text("Huge-400B")');
  const d = page.locator('.dossier-page');
  assert.deepEqual(await facts(d), [
    ['Languages', 'Not known'], ['Can', 'Not known'], ['Tools', 'Not known'], ['Context', 'Not known'],
    ['Size', '200.0 GB on disk'], ['Licence', 'Not known'], ['Speed here', 'Not measured yet']]);
  assert.equal(await d.locator('.meta').first().innerText(), '');
  await page.reload();
  await page.evaluate(() => { location.hash = '#models/gemma-4-E2B-it-Q4_0'; });
  await page.waitForSelector('.dossier-page h2.echo:text("gemma-4-E2B-it-Q4_0")');
  assert.deepEqual(await facts(d), [
    ['Languages', 'English, Greek'], ['Can', 'Talk, see pictures, hear'], ['Tools', 'No, it failed the tool check on this computer'],
    ['Context', '131,072 tokens, runs with 32,768'], ['Size', '4.6B parameters, Q4_0, 17.9 GB on disk'], ['Licence', 'Not known'], ['Speed here', '38.3 tokens a second']]);
});

test('no test flight while an answer is running', async () => {
  const page = await open({ hash: '#models/kokoro-82m', models: CREW_MODELS });
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), { ...AFULL, using: [{ role: 'talk', doing: 'answering' }] });
  const b = page.locator('.dossier-page button:text("Test flight")');
  await page.waitForSelector('.dossier-page button:text("Test flight")[disabled]');
  assert.equal(await b.getAttribute('title'), 'Wait for the answer to end.');
  await page.evaluate(n => window.__now.onmessage(n), AFULL);
  await page.waitForSelector('.dossier-page button:text("Test flight"):not([disabled])');
});

test('a dossier of a model in memory offers Unload, and Remove from list says which job holds it', async () => {
  const page = await open({ hash: '#models/MiniCPM5-15B-A2.5B-Q4_K_M', models: CREW_MODELS, replies: { hidden_models: [], status: { kind: 'Ready' } } });
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), AFULL);
  await page.waitForSelector('.dossier-page button:text("Unload"):visible');
  assert.ok(await page.locator('.dossier-page button:text("Load now")').isHidden());
  assert.equal(await page.locator('.dossier-page .mini .blk.ghost').count(), 0, 'aboard: no room to take');
  const off = page.locator('.dossier-page button:text("Remove from list")');
  assert.ok(await off.isDisabled());
  assert.equal(await off.getAttribute('title'), 'Used for Answers what you type. Choose another model for that job first.');
  await page.locator('.dossier-page button:text("Unload")').click();
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: 'MiniCPM5-15B-A2.5B-Q4_K_M' }]);
  await page.goto(url + '#models/Huge-400B');
  await page.waitForSelector('.dossier-page h2.echo:text("Huge-400B")');
  await page.locator('.dossier-page button:text("Remove from list")').click();
  assert.deepEqual((await calls(page, 'list_model'))[0][1], { id: 'Huge-400B', listed: false });
});

test('a new picture keeps the cards: the same nodes, the keys where they were', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  const card = await page.locator('.member[data-id="qwen3.6-35b-a3b-IQ4_XS"]').elementHandle();
  await page.locator('.member[data-id="qwen3.6-35b-a3b-IQ4_XS"] button:text("Details")').focus();
  await page.evaluate(n => window.__now.onmessage({ ...n, running: [...n.running, { kind: 'model', id: 'qwen3.6-35b-a3b-IQ4_XS', name: 'q', state: 'Loading', progress: 0.3, text: '', gpu: 0, ram: 2 ** 30, act: null }] }), AFULL);
  await page.waitForSelector('.member[data-id="qwen3.6-35b-a3b-IQ4_XS"][data-state="loading"] .scan');
  assert.ok(await card.evaluate(e => e.isConnected), 'the same card');
  assert.equal(await page.evaluate(() => document.activeElement.textContent), 'Details');
  assert.equal(await page.evaluate(() => document.activeElement.closest('.member').dataset.id), 'qwen3.6-35b-a3b-IQ4_XS');
  assert.ok(await page.locator('.member[data-id="qwen3.6-35b-a3b-IQ4_XS"] button:text("Wake")').isHidden(), 'no Wake while it comes aboard');
});

test('"/" goes to the search, and a broken address goes to the crew', async () => {
  const page = await open({ hash: '#models', models: CREW_MODELS });
  await crew(page, AFULL);
  await page.keyboard.press('/');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'crew-search');
  await page.evaluate(() => { location.hash = 'models/%E0%A4%A'; });
  await page.waitForFunction(() => document.body.dataset.page === 'crew');
  await page.evaluate(() => { location.hash = 'sessions'; });
  await page.waitForFunction(() => document.body.dataset.page === 'sessions');
});

test('Add a model: a model already on disk is aboard, and each result says how it would sit', async () => {
  const page = await open({ replies: MORE, hash: '#models/add', models: [...CREW_MODELS, { id: 'gemma-4-E2B-it-Q4_0', size: 3.2 * GB, roles: [], state: { kind: 'Unloaded' }, inputs: [], context: 0 }] });
  await page.waitForFunction(() => window.__now);
  await page.evaluate(n => window.__now.onmessage(n), AFULL);
  await page.press('#find', 'Enter');
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .meta:text("3.2 GB")');
  await page.waitForSelector('.more .row[data-repo="ggml-org/gemma-4-E2B-it-GGUF"] .st:text("Aboard")');
  assert.equal(await found(page, 'ggml-org/gemma-4-E2B-it-GGUF').locator('button').count(), 0);
  assert.match(await found(page, 'ggml-org/gemma-4-E2B-it-GGUF').locator('.fit .ln').innerText(), /^3\.2 GB card$/);
  assert.equal(await found(page, 'ggml-org/gemma-4-E2B-it-GGUF').locator('.fit .tb b').count(), 2, 'two hairlines');
  assert.match(await page.locator('.add-page .more .head').innerText(), /Model\s*How it would fit/);
});

/* Task 10: Roles with the crew, This computer's heat and power, Settings voice */
test('roles rows show the assigned face', async () => {
  const page = await open({ hash: '#roles' });
  await page.waitForSelector('#board-app .job');
  assert.equal(await page.locator('.roles-page h2.echo').innerText(), 'Who flies what.');
  const talk = page.locator('.job[data-role="talk"]');
  assert.equal(await talk.locator('.face i.crew').count(), 1, 'MiniCPM5 has its portrait');
  assert.equal((await talk.locator('.face').boundingBox()).width, 32);
  assert.equal(await talk.locator('.model').innerText(), 'MiniCPM5');
  assert.equal(await talk.locator('.why').innerText(), 'Part on the graphics card, slower');
  assert.equal(await talk.locator('.alts i.crew').count(), 1);
  // no one assigned gets the wing, never a broken picture
  assert.equal(await page.locator('.job[data-role="voice-to-voice"] .face svg').count(), 1);
});

test('this computer omits heat and power when absent', async () => {
  const page = await open({ hash: '#computer', computer: { ...COMPUTER, heat: { gpu_c: null, cpu_c: null }, power: { plugged: null, battery: null, profile: null } } });
  await page.waitForFunction(() => document.querySelector('.machine .sub').textContent);
  const t = await page.locator('.vitals').innerText();
  assert.doesNotMatch(t, /temperature|Power/);
  assert.doesNotMatch(await page.locator('.machine').innerText(), /NaN|null|undefined|Plugged/);
});

test('this computer shows plugged and battery', async () => {
  const page = await open({ hash: '#computer', computer: { ...COMPUTER, heat: { gpu_c: 64, cpu_c: 71 }, power: { plugged: true, battery: 80, profile: 'balanced' } } });
  await page.waitForSelector('.vitals .pair');
  const t = await page.locator('.vitals').innerText();
  assert.match(t, /Processor and power/);
  assert.match(t, /Processor temperature\s*71 °C/);
  assert.match(t, /Graphics card temperature\s*64 °C/);
  assert.match(t, /Power\s*Plugged in, Balanced$/m);
  assert.match(await page.locator('.machine .sub').innerText(), /i7-12700H\. Plugged in\.$/);
  const page2 = await open({ hash: '#computer', computer: { ...COMPUTER, power: { plugged: false, battery: 42, profile: 'power-saver' } } });
  await page2.waitForSelector('.vitals .pair');
  assert.match(await page2.locator('.vitals').innerText(), /Power\s*On battery, 42%, Power-saver/);
});

test('the rail foot has Settings, which opens on General; Voice is a section', async () => {
  const page = await open({ hash: '#today' });
  await page.click('.rail .foot [data-page="settings"]');
  await page.waitForFunction(() => location.hash === '#settings' && document.body.dataset.view === 'settings');
  assert.equal(await page.locator('.rail .nav[aria-current="page"]').getAttribute('data-page'), 'settings');
  assert.ok(await page.locator('.settings-page .tab[data-tab="general"]').isVisible());
  await page.click('.settings-page .tabs [data-tab="voice"]');
  await page.waitForFunction(() => location.hash === '#settings/voice');
  await page.waitForSelector('.settings-page .voice-list .vr');
  assert.equal(await page.locator('.settings-page .tab:visible').count(), 1);
});

test('voice list plays a sample, stops it, and uses a voice', async () => {
  const page = await open({ hash: '#settings/voice' });
  await page.waitForSelector('.voice-list .vr');
  assert.equal(await page.locator('.settings-page .lead').first().innerText(), 'For Read aloud and typed chats.');
  const rows = page.locator('.voice-list .vr');
  assert.equal(await rows.count(), 2);
  assert.equal(await rows.first().getAttribute('aria-checked'), 'true');
  assert.equal(await rows.first().locator('b').innerText(), 'Alba');
  const jean = rows.nth(1);
  assert.equal(await jean.locator('.pl').count(), 1);
  await jean.locator('.pl').click();
  assert.deepEqual((await calls(page, 'hear_voice'))[0][1].speaker, 'jean');
  await page.evaluate(() => window.__hear.onmessage({ kind: 'Speaking' }));
  await page.waitForSelector('.voice-list .vr:nth-child(2) .pl.on');
  await page.locator('.voice-list .vr:nth-child(2) .pl.on').click();
  assert.equal((await calls(page, 'stop_speaking')).length, 1);
  assert.equal(await page.locator('.pl.on').count(), 0);
  await jean.locator('.pl').click();
  await page.evaluate(() => window.__hear.onmessage({ kind: 'Done' }));
  await page.waitForFunction(() => !document.querySelector('.pl.on'));
  await jean.click();
  assert.deepEqual((await calls(page, 'use_voice'))[0][1], { id: 'pocket-tts-en', speaker: 'jean' });
});

/* Task 18: Settings in sections, the wing's menu runs the same things */
const SETTINGS = {
  autostart: true, shortcuts: true, ask: 'SUPER + A', talk: null, sleep_minutes: 10, models_at_once: 2,
  pictures_dir: '/home/me/Pictures/Wilco', old_pictures: '/home/me/Pictures/Super Power Horse',
  sessions: 5, sessions_bytes: 1.2 * 2 ** 20, pictures: 2, pictures_bytes: 3 * 2 ** 20,
  sessions_dir: '/home/me/.local/share/wilco/sheets', config_file: '/home/me/.config/wilco/config.json', version: '0.12.0',
};
const openSettings = (tab = '', over = {}) => open({ hash: `#settings${tab && `/${tab}`}`, replies: { settings: SETTINGS, move_old_pictures: { moved: 3, left: 1 }, pick_pictures_folder: '/home/me/Art' }, ...over });
const tabShown = page => page.waitForFunction(() => document.querySelector('.settings-page .version').textContent);

test('settings opens on General: start with the computer, the two shortcuts, sleep, models at once, Quit', async () => {
  const page = await openSettings();
  await tabShown(page);
  assert.deepEqual(await page.locator('.settings-page .tabs a').allInnerTexts(), ['General', 'Voice', 'Memory', 'Pictures', 'Browse', 'Logins', 'Privacy', 'About']);
  assert.equal(await page.locator('.settings-page .tabs [aria-current]').innerText(), 'General');
  assert.equal(await page.locator('.settings-page h2.echo').innerText(), 'Settings.');
  assert.equal(await page.locator('.settings-page .tabs svg').count(), 8, 'an icon per section');
  assert.equal(await page.locator('#autostart').getAttribute('aria-checked'), 'true');
  assert.equal(await page.locator('#autostart').getAttribute('role'), 'switch');
  assert.deepEqual(await page.locator('.keys[data-which="ask"] kbd').allInnerTexts(), ['Super', 'A']);
  assert.equal(await page.locator('.keys[data-which="talk"]').innerText(), 'Not set');
  assert.equal(await page.locator('#sleep').inputValue(), '10');
  assert.deepEqual(await page.locator('#sleep option').allInnerTexts(), ['5 minutes', '10 minutes', '30 minutes', '1 hour', 'Never']);
  assert.equal(await page.locator('#at-once').inputValue(), '2');
  assert.deepEqual(await page.locator('#at-once option').allInnerTexts(), ['1', '2', '3']);
  assert.match(await page.locator('#quit').innerText(), /Quit/);
  assert.equal(await page.locator('.settings-page .tab:visible').count(), 1);
  await page.screenshot({ path: `${SHOTS}/app-settings.png` });
});

test('where Wilco cannot set shortcuts Settings says where to set one, and the switch stays', async () => {
  const page = await openSettings('', { replies: { settings: { ...SETTINGS, shortcuts: false } } });
  await tabShown(page);
  assert.equal(await page.locator('.settings-page .shortcut').evaluateAll(es => es.filter(e => e.offsetParent).length), 0);
  assert.equal(await page.locator('.no-keys').innerText(), "Set a shortcut to run wilco toggle in your desktop's keyboard settings.");
  assert.equal(await page.locator('#autostart').isVisible(), true);
});

test('start with the computer flips through the backend and shows what the file says after', async () => {
  const page = await openSettings();
  await tabShown(page);
  await page.evaluate(s => { window.__replies = { settings: { ...s, autostart: false } }; }, SETTINGS);
  await page.click('#autostart');
  await page.waitForFunction(() => document.querySelector('#autostart').getAttribute('aria-checked') === 'false');
  assert.deepEqual((await calls(page, 'set_autostart'))[0][1], { on: false });
  assert.equal(await page.locator('.settings-page .said').innerText(), 'Wilco no longer starts with the computer.');
  // the desktop refused: the switch stays as the file is, and says why
  await page.evaluate(s => { window.__replies = { settings: { ...s, autostart: false }, set_autostart: { error: 'Hyprland did not take the change, so it is undone: line 3' } }; }, SETTINGS);
  await page.click('#autostart');
  await page.waitForFunction(() => /undone/.test(document.querySelector('.settings-page .said').textContent));
  assert.equal(await page.locator('#autostart').getAttribute('aria-checked'), 'false');
});

test('a shortcut is set by pressing the keys, taken away by Backspace, kept by Esc', async () => {
  const page = await openSettings();
  await tabShown(page);
  const talk = page.locator('.keys[data-which="talk"]');
  await talk.click();
  assert.equal(await talk.innerText(), 'Press the keys…');
  assert.ok(await page.locator('.keys-hint').isVisible());
  assert.match(await page.locator('.keys-hint').innerText(), /Keys the desktop already uses may not reach Wilco/);
  await page.keyboard.press('Shift+A');
  assert.equal((await calls(page, 'set_shortcut')).length, 0, 'a key without Super, Ctrl or Alt is not a shortcut');
  assert.equal(await page.locator('.settings-page .said').innerText(), 'Hold Super, Ctrl or Alt with the key.');
  await page.keyboard.press('Meta+Shift+KeyA');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'set_shortcut'));
  assert.deepEqual((await calls(page, 'set_shortcut'))[0][1], { which: 'talk', keys: 'SUPER + SHIFT + A' });
  assert.equal(await page.locator('.settings-page .said').innerText(), 'Super Shift A now starts talking out loud.');
  const ask = page.locator('.keys[data-which="ask"]');
  await ask.click();
  await page.keyboard.press('Escape');
  assert.deepEqual(await ask.locator('kbd').allInnerTexts(), ['Super', 'A'], 'Esc keeps it');
  assert.equal((await calls(page, 'set_shortcut')).length, 1);
  await ask.click();
  await page.keyboard.press('Backspace');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'set_shortcut').length === 2);
  assert.deepEqual((await calls(page, 'set_shortcut'))[1][1], { which: 'ask', keys: null });
});

test('sleep and models at once are saved, and say they wait for Wilco to be idle', async () => {
  const page = await openSettings();
  await tabShown(page);
  assert.ok(await page.locator('.engine-hint').isHidden());
  await page.selectOption('#sleep', '0');
  await page.waitForSelector('.engine-hint:visible');
  assert.equal(await page.locator('.engine-hint').innerText(), 'Takes effect when Wilco is idle.');
  await page.selectOption('#at-once', '3');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'set_engine').length === 2);
  assert.deepEqual((await calls(page, 'set_engine')).map(c => c[1]), [{ sleepMinutes: 0, modelsAtOnce: 2 }, { sleepMinutes: 0, modelsAtOnce: 3 }]);
});

test('Quit Wilco quits', async () => {
  const page = await openSettings();
  await tabShown(page);
  await page.click('#quit');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'quit_app'));
});

test('Memory says what is in memory and unloads it all', async () => {
  const page = await openSettings('memory');
  await tabShown(page);
  assert.equal(await page.locator('.settings-page .tabs [aria-current]').innerText(), 'Memory');
  await page.evaluate(() => window.__now.onmessage({ running: [], line: { text: 'Ready', level: 'rest' } }));
  assert.equal(await page.locator('.mem-now').innerText(), 'No model is in memory.');
  assert.ok(await page.locator('#unload-all').isDisabled());
  await page.evaluate(() => window.__now.onmessage({ running: [
    { kind: 'model', id: 'LFM3-1.7B-Q8_0', name: 'LFM3', state: 'Ready', text: 'Ready', gpu: 2 ** 31, ram: 0.1 * 2 ** 30 },
    { kind: 'voice', id: 'v', name: 'The voice', state: 'On', text: '', gpu: 0, ram: 0 }], line: { text: 'Ready', level: 'rest' } }));
  assert.equal(await page.locator('.mem-now').innerText(), '1 model in memory, 2.1 GB');
  await page.click('#unload-all');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'unload_everything'));
});

test('Pictures: where they go, a folder picker, and moving the old ones without overwriting', async () => {
  const page = await openSettings('pictures');
  await tabShown(page);
  assert.equal(await page.locator('.pics-dir').innerText(), '/home/me/Pictures/Wilco');
  assert.ok(await page.locator('.old-pics').isVisible());
  assert.match(await page.locator('.old-dir').innerText(), /Super Power Horse.*name already here stays/);
  await page.click('#pick-dir');
  await page.waitForFunction(() => /Art/.test(document.querySelector('.settings-page .said').textContent));
  assert.equal(await page.locator('.settings-page .said').innerText(), 'Pictures go to /home/me/Art from now on.');
  await page.click('#move-old');
  await page.waitForFunction(() => /Moved/.test(document.querySelector('.settings-page .said').textContent));
  assert.equal(await page.locator('.settings-page .said').innerText(), 'Moved 3 pictures. 1 picture stayed where it was: the name is taken here.');
  const none = await openSettings('pictures', { replies: { settings: { ...SETTINGS, old_pictures: null } } });
  await tabShown(none);
  assert.ok(await none.locator('.old-pics').isHidden(), 'no old folder: nothing offered');
});

test('Privacy: what is kept and how much, Clear sessions asks first, where the files live', async () => {
  const page = await openSettings('privacy');
  await tabShown(page);
  assert.equal(await page.locator('.kept-sessions').innerText(), '5 sessions, 1.2 MB');
  assert.equal(await page.locator('.kept-pictures').innerText(), '2 pictures, 3.0 MB, in /home/me/Pictures/Wilco');
  assert.match(await page.locator('.settings-page .tab[data-tab="privacy"]').innerText(), /Recordings\s*Not kept/);
  assert.deepEqual(await page.locator('.where dd').allInnerTexts(), [SETTINGS.sessions_dir, SETTINGS.pictures_dir, SETTINGS.config_file]);
  await page.click('#clear');
  assert.match(await page.locator('#clear-q').innerText(), /Delete all 5 sessions\?/);
  await page.click('#clear-keep');
  assert.ok(await page.locator('.clear-confirm').isHidden());
  assert.equal((await calls(page, 'clear_sessions')).length, 0);
  await page.click('#clear');
  await page.click('#clear-yes');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'clear_sessions'));
  // a path with markup stays text
  const odd = await openSettings('privacy', { replies: { settings: { ...SETTINGS, sessions_dir: '<img src=x onerror=alert(1)>' } } });
  await tabShown(odd);
  assert.equal(await odd.locator('.where dd').first().innerText(), '<img src=x onerror=alert(1)>');
  assert.equal(await odd.locator('.where img').count(), 0);
});

test('About: the version, the licences, and the links', async () => {
  const page = await openSettings('about');
  await tabShown(page);
  assert.equal(await page.locator('.version').innerText(), 'Wilco 0.12.0');
  const t = await page.locator('.settings-page .tab[data-tab="about"]').innerText();
  assert.match(t, /Archivo[\s\S]*Open Font License/);
  assert.match(t, /Lucide[\s\S]*ISC/);
  assert.match(t, /own licence/);
  await page.click('[data-link="source"]');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'open_link'));
  assert.deepEqual((await calls(page, 'open_link'))[0][1], { which: 'source' });
});

test('the dossier says when a tested model sleeps again, from the sleep setting', async () => {
  for (const [mins, want] of [[30, 'Testing wakes it; it sleeps again after thirty quiet minutes.'], [60, 'Testing wakes it; it sleeps again after a quiet hour.'], [0, 'Testing wakes it; it stays awake until you unload it.']]) {
    const page = await open({ hash: '#models/LFM3-1.7B-Q8_0', replies: { settings: { ...SETTINGS, sleep_minutes: mins } } });
    await page.waitForFunction(w => document.querySelector('.acts3 .note').textContent === w, want);
  }
});

test('a_reopened_session_shows_its_trail', async () => {
  const job = { id: 'j', kind: 'ask', title: 'What do I owe if I leave in March?', created: now - 30, prompt: '', seed: 5, model: 'qwen3.6-35b-a3b-fast', took_ms: 9000, text: '', files: [],
    turns: [['user', 'What do I owe if I leave in March?'], ['assistant', 'Two months.']],
    steps: [
      { tool: 'doc', text: 'Read lease-2026.pdf, pages 4 to 6', ms: 1200, failed: false },
      { tool: 'doc', text: '<b>This PDF</b> is pictures of pages. Wilco cannot read those yet.', ms: 300, failed: true },
      { tool: 'globe', text: 'Got linia.ro', ms: 2500, failed: false },
    ] };
  const page = await open({ sheets: [job, ...SHEETS] });
  // the look's tool-job frame: the trail laid open, read from the saved steps
  const ol = page.locator('.sheet .body .trail');
  await ol.waitFor();
  assert.deepEqual(await ol.locator('.st').evaluateAll(l => l.map(e => e.className)), ['st', 'st fail', 'st']);
  assert.deepEqual(await ol.locator('.st .t').allInnerTexts(), ['Read lease-2026.pdf, pages 4 to 6', '<b>This PDF</b> is pictures of pages. Wilco cannot read those yet.', 'Got linia.ro']);
  assert.deepEqual(await ol.locator('.st time').allInnerTexts(), ['1.2 s', '', '2.5 s']);
  assert.equal(await ol.locator('.st.fail .t').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  await page.screenshot({ path: `${SHOTS}/app-job-trail.png` });
  // a sheet without steps has no trail
  await page.locator('.sessions .row', { hasText: SHEETS[0].title }).click();
  assert.equal(await page.locator('.sheet .body .trail').count(), 0);
});

/* Task 19: a workshop job in Sessions (s16 G) */
const b64 = t => Buffer.from(t, 'utf8').toString('base64');
const PARSE_DIFF = 'diff --git a/src/parse.rs b/src/parse.rs\n--- a/src/parse.rs\n+++ b/src/parse.rs\n@@ -50,4 +50,8 @@ pub fn total(lines: &[Line]) -> u64 {\n     let mut sum = 0;\n-    for l in lines { sum += l.n; }\n+    for l in lines {\n+        // quantity times price\n+        sum += l.q * l.n;\n+    }\n     sum\n';
const SHOP = { id: 'shop', kind: 'workshop', title: 'Fix the totals and add the date', created: now - 20, prompt: 'Fix the totals and add the date', seed: 2, model: 'qwen3.6-35b-a3b-IQ4_XS', took_ms: 460000, text: '',
  files: ['step-3.diff', 'commands.log'],
  turns: [['user', 'Fix the totals and add the date'], ['assistant', 'Totals count the quantity now, and the issued date shows.']],
  steps: [
    { tool: 'fcode', text: 'Read src/parse.rs and 3 more files', ms: 400, failed: false },
    { tool: 'pen', text: 'Wrote tests/totals.rs, 3 tests', ms: 21000, failed: false },
    { tool: 'term', text: 'Ran cargo test, 2 of 3 failed', ms: 2900, failed: false },
    { tool: 'pen', text: 'Edited src/parse.rs, +5 −1', ms: 14000, failed: false, file: 'step-3.diff' },
    { tool: 'term', text: 'Ran cargo test, 3 passed', ms: 1700, failed: false },
    { tool: 'ask', text: 'Asked to run cargo add chrono', ms: 8000, failed: false, note: 'Installs a package. You said yes, internet for that command only' },
    { tool: 'pen', text: 'Edited src/parse.rs and src/render.rs', ms: 48000, failed: false },
    { tool: 'term', text: 'Ran cargo test, 8 passed', ms: 3400, failed: false },
    { tool: 'check', text: 'You committed 3f2a91c, 4 files', ms: 0, failed: false },
  ],
  workshop: { project: '~/code/linia-invoices', name: 'linia-invoices', mode: 'risky', job: '20261218-140200-a1b2', project_id: 'linia-invoices-3f2a91c0d1e2',
    ended: { state: 'committed', hash: '3f2a91c', message: 'Count quantity in invoice totals, show the issued date' },
    files: [{ path: 'src/parse.rs', added: 30, removed: 1, binary: false, job: true, you: false }, { path: 'src/render.rs', added: 12, removed: 1, binary: false, job: true, you: true },
      { path: 'tests/totals.rs', added: 24, removed: 0, binary: false, job: true, you: false }, { path: 'Cargo.toml', added: 0, removed: 0, binary: false, job: true, you: false }],
    more_files: 1, commands: 6, tests: '8 passed', asked: 1, left_out: ['src/render.rs kept as you left it: your edit and the job\'s touch the same lines.'] } };
const UNDONE = { ...SHOP, id: 'undone', title: 'Move the floor plan to a canvas', created: now - 86400, steps: SHOP.steps.slice(0, 3), files: ['commands.log'],
  workshop: { ...SHOP.workshop, project: '~/code/barn-planner', name: 'barn-planner', mode: 'free', job: '20261217-201500-c3d4', project_id: 'barn-planner-0a1b2c3d4e5f', ended: { state: 'undone' }, asked: 0, tests: null, left_out: [] } };
const LOG = '$ cargo test\n\x1b[32mtest totals::sum ... ok\x1b[0m\n<img src=x onerror="window.pwned=1">\n';
const shopPage = (over = {}) => open({ sheets: [SHOP, UNDONE, ...SHEETS], viewport: { width: 1440, height: 900 }, texts: { 'step-3.diff': b64(PARSE_DIFF) }, ...over });

test('workshop_sheet_is_its_own_kind_in_the_list', async () => {
  const page = await shopPage();
  assert.deepEqual(await page.locator('.sessions .row:has(.k[data-kind="workshop"]) small').allInnerTexts(), ['Qwen3.6, workshop, linia-invoices', 'Qwen3.6, workshop, barn-planner, undone']);
  assert.equal(await page.locator('.sessions .row .fb .k').first().locator('svg path').count() > 0, true, 'the terminal tile');
  assert.equal(await page.getAttribute('.sheet', 'data-page'), 'workshop');
  assert.match(await page.locator('.sheet .meta').innerText(), /^Qwen3\.6 worked in linia-invoices, Ask for risky\. Today \d{2}:\d{2}, 7 min 40 s, 9 steps\.$/);
  assert.deepEqual(await page.locator('.sheet .trail .st > .t').allInnerTexts(), SHOP.steps.map(t => t.text));
  assert.equal(await page.locator('.sheet .trail .st time').nth(8).innerText(), '', 'an end step has no length');
  assert.equal(await page.locator('.sheet .a').count(), 0, 'the trail is the page');
});

test('edit_steps_open_their_diff_inline', async () => {
  const page = await shopPage();
  // only the step with a diff folds out: no dead buttons
  assert.equal(await page.locator('.sheet .trail button[aria-expanded]').count(), 1);
  const fold = page.locator('.sheet .trail .st:nth-child(4) button[aria-expanded]');
  assert.equal(await fold.getAttribute('aria-expanded'), 'false');
  await fold.click();
  const dfx = page.locator('.sheet .trail .st:nth-child(4) .dfx');
  await dfx.locator('.cl').first().waitFor();
  assert.equal(await fold.getAttribute('aria-expanded'), 'true');
  const diffs = async () => (await calls(page, 'sheet_file')).map(c => c[1]).filter(a => a.id === 'shop');
  assert.deepEqual(await diffs(), [{ id: 'shop', name: 'step-3.diff' }]);
  assert.equal(await dfx.locator('.ph b').innerText(), 'src/parse.rs');
  assert.equal(await dfx.locator('.ph span').last().innerText(), 'lines 50 to 55');
  assert.equal(await dfx.locator('.cl.add').count(), 4);
  assert.equal(await dfx.locator('.cl.del').count(), 1);
  assert.equal(await dfx.locator('.cl.del .tx').innerText(), '    for l in lines { sum += l.n; }');
  assert.ok(await dfx.locator('.cl .tx .k').count() > 0, 'coloured like the workshop');
  assert.match(await dfx.locator('.code').evaluate(e => getComputedStyle(e).fontFamily), /mono/i);
  await page.screenshot({ path: `${SHOTS}/app-session-workshop.png` });
  await fold.click();
  assert.equal(await fold.getAttribute('aria-expanded'), 'false');
  assert.ok(await dfx.isHidden());
  await fold.click();
  assert.equal((await diffs()).length, 1, 'read once');
});

test('asked_step_shows_the_answer', async () => {
  const page = await shopPage();
  const st = page.locator('.sheet .trail .st:nth-child(6)');
  assert.equal(await st.locator('.t').innerText(), 'Asked to run cargo add chrono');
  assert.equal(await st.locator('.ok').innerText(), 'Installs a package. You said yes, internet for that command only');
  assert.equal(await st.locator('.ok').evaluate(e => getComputedStyle(e).fontStyle), 'normal');
  assert.ok(await st.locator('.tile svg').count() === 1);
});

test('aside_has_end_state_and_facts', async () => {
  const page = await shopPage();
  assert.equal(await page.locator('.side .endst b').innerText(), 'Committed 3f2a91c');
  assert.equal(await page.locator('.side .endst div span').innerText(), 'Count quantity in invoice totals, show the issued date');
  const facts = await page.locator('.side .facts').innerText();
  for (const re of [/Project\s*~\/code\/linia-invoices/, /Mode\s*Ask for risky, asked once/, /Files\s*5 changed, \+66 −2/, /Commands\s*6, the full log on disk/, /Tests\s*8 passed/, /Left out\s*src\/render\.rs kept as you left it/])
    assert.match(facts, re);
  assert.equal(await page.locator('.side .crewc b').innerText(), 'Qwen3.6');
  assert.equal(await page.locator('.side button:text("Redo this job")').count(), 0, 'not for a committed job');
  await openKind(page, UNDONE.title);
  await page.waitForFunction(t => document.querySelector('.sheet h3').textContent === t, UNDONE.title);
  assert.equal(await page.locator('.side .endst b').innerText(), 'Undone');
  const f2 = await page.locator('.side .facts').innerText();
  assert.match(f2, /Mode\s*Free in the sandbox, never asked/);
  assert.doesNotMatch(f2, /Tests|Left out/);
  // kept, and untrusted words stay text
  const evil = '<img src=x onerror="window.pwned=1">';
  const p2 = await open({ sheets: [{ ...SHOP, steps: [{ ...SHOP.steps[5], text: evil, note: evil }], workshop: { ...SHOP.workshop, name: evil, ended: { state: 'committed', hash: 'abc1234', message: evil }, left_out: [evil], files: [{ ...SHOP.workshop.files[0], path: evil }] } },
    { ...SHOP, id: 'kept', title: 'Kept one', created: now - 100, workshop: { ...SHOP.workshop, ended: { state: 'kept' } } }] });
  assert.equal(await p2.locator('.side .endst div span').innerText(), evil);
  assert.equal(await p2.locator('.sessions .row small').first().innerText(), `Qwen3.6, workshop, ${evil}`);
  assert.equal(await p2.locator('.app img[src="x"]').count(), 0);
  await openKind(p2, 'Kept one');
  await p2.waitForFunction(() => document.querySelector('.sheet h3').textContent === 'Kept one');
  assert.equal(await p2.locator('.side .endst b').innerText(), 'Kept');
  assert.equal(await p2.evaluate(() => window.pwned), undefined);
});

test('command_log_opens_as_text', async () => {
  const page = await shopPage({ replies: { workshop_log: LOG } });
  const btn = page.locator('.side button:text("Command log")');
  await btn.click();
  await page.locator('.sheet .body .log').waitFor();
  assert.deepEqual((await calls(page, 'workshop_log')).map(c => c[1]), [{ id: 'shop' }]);
  assert.equal(await page.locator('.sheet .body .log').innerText(), '$ cargo test\ntest totals::sum ... ok\n<img src=x onerror="window.pwned=1">\n');
  assert.equal(await page.locator('.app img[src="x"]').count(), 0);
  assert.equal(await btn.getAttribute('aria-pressed'), 'true');
  assert.equal(await page.locator('.sheet .body .trail').count(), 0);
  assert.match(await page.locator('.sheet .body .log').evaluate(e => getComputedStyle(e).fontFamily), /mono/i);
  // again: back to the steps
  await btn.click();
  assert.equal(await page.locator('.sheet .body .trail').count(), 1);
  assert.equal(await btn.getAttribute('aria-pressed'), 'false');
  // a log that cannot be read says why
  await page.evaluate(() => { window.__replies = { workshop_log: { error: 'No command log was kept for this job.' } }; });
  await btn.click();
  await page.waitForFunction(() => document.querySelector('.side .said')?.textContent === 'No command log was kept for this job.');
  assert.equal(await page.locator('.sheet .body .trail').count(), 1);
  // no log kept: no button
  const p2 = await open({ sheets: [{ ...SHOP, files: ['step-3.diff'] }] });
  assert.equal(await p2.locator('.side button:text("Command log")').count(), 0);
});

const BARN = { id: 'barn-planner-0a1b2c3d4e5f', name: 'barn-planner', path: '~/code/barn-planner' };
const redoPage = replies => shopPage({ replies: { workshop_projects: { projects: [BARN], sandbox_why: null }, workshop_open: { ...BARN, shell: false }, workshop_redo: { lines: [] }, ...replies } });
const toUndone = async page => { await openKind(page, UNDONE.title); await page.waitForFunction(t => document.querySelector('.sheet h3').textContent === t, UNDONE.title); };

test('undone_job_offers_redo', async () => {
  const page = await redoPage({ workshop_view: { ...BARN, shell: false } });
  await toUndone(page);
  const before = (await calls(page, 'list_sheets')).length;
  // a double click redoes once: the button is off while the call runs
  await page.evaluate(() => { window.__hold = 'workshop_redo'; });
  await page.dblclick('.side button:text("Redo this job")');
  await page.waitForFunction(() => window.__release);
  await page.waitForTimeout(150);
  assert.equal(await page.locator('.side button:text("Redo this job")').isDisabled(), true);
  await page.evaluate(() => { window.__hold = null; window.__release(); });
  await page.waitForFunction(n => window.__calls.filter(c => c[0] === 'list_sheets').length > n, before);
  assert.deepEqual((await calls(page, 'workshop_open')).map(c => c[1]), [{ path: '~/code/barn-planner' }], 'found by its id, opened by the listed path');
  assert.deepEqual((await calls(page, 'workshop_redo')).map(c => c[1]), [{ job: '20261217-201500-c3d4', shell: false }]);
  assert.equal(await page.locator('.sheet h3').innerText(), UNDONE.title, 'the same session stays open');
  // a refusal says why, in the aside
  await page.evaluate(() => { window.__replies = { workshop_redo: { error: 'You changed the project since the Undo; Redo would put those changes away.' } }; });
  await page.click('.side button:text("Redo this job")');
  await page.waitForFunction(() => document.querySelector('.side .said')?.textContent === 'You changed the project since the Undo; Redo would put those changes away.');
  assert.equal(await page.locator('.side button:text("Redo this job")').isDisabled(), false, 'on again once the call ends');
});

test('redo_refuses_when_the_project_is_gone', async () => {
  const page = await redoPage({ workshop_projects: { projects: [], sandbox_why: null } });
  await toUndone(page);
  await page.click('.side button:text("Redo this job")');
  await page.waitForFunction(() => document.querySelector('.side .said')?.textContent === 'This project is no longer in the workshop. Open its folder there, then Redo again.');
  assert.equal((await calls(page, 'workshop_open')).length + (await calls(page, 'workshop_redo')).length, 0);
});

test('redo_warns_before_switching_away_or_stopping_a_shell', async () => {
  // another project is open with its shell running: said first, nothing opened until Redo anyway
  const page = await redoPage({ workshop_view: { id: 'linia-invoices-3f2a91c0d1e2', name: 'linia-invoices', path: '~/code/linia-invoices', shell: true } });
  await toUndone(page);
  await page.click('.side button:text("Redo this job")');
  await page.locator('.redo-ask').waitFor();
  assert.deepEqual(await page.locator('.redo-ask .warn').allInnerTexts(), ['linia-invoices is open in the workshop. Redo opens barn-planner there instead.', 'Your shell in linia-invoices stops, and whatever runs in it ends.']);
  assert.equal((await calls(page, 'workshop_open')).length, 0);
  await page.click('.redo-ask button:text("Cancel")');
  assert.equal(await page.locator('.redo-ask').count(), 0);
  assert.equal((await calls(page, 'workshop_open')).length, 0, 'Cancel opens nothing');
  await page.click('.side button:text("Redo this job")');
  await page.click('.redo-ask button:text("Redo anyway")');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_redo'));
  assert.deepEqual((await calls(page, 'workshop_redo')).map(c => c[1]), [{ job: '20261217-201500-c3d4', shell: false }], 'the new project has no shell to stop');
  // this project open with its shell: the shell stops only after Redo anyway
  const p2 = await redoPage({ workshop_view: { ...BARN, shell: true } });
  await toUndone(p2);
  await p2.click('.side button:text("Redo this job")');
  assert.deepEqual(await p2.locator('.redo-ask .warn').allInnerTexts(), ['Your shell in the terminal stops first, and whatever runs in it ends.']);
  await p2.click('.redo-ask button:text("Redo anyway")');
  await p2.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_redo'));
  assert.deepEqual((await calls(p2, 'workshop_redo')).map(c => c[1]), [{ job: '20261217-201500-c3d4', shell: true }]);
});

test('an unknown mode still reads as words', async () => {
  const page = await open({ sheets: [{ ...SHOP, workshop: { ...SHOP.workshop, mode: 'later' } }] });
  assert.doesNotMatch(await page.locator('.sheet .meta').innerText(), /undefined/);
  assert.doesNotMatch(await page.locator('.side .facts').innerText(), /undefined/);
});

test('open_in_the_workshop_goes_to_the_project', async () => {
  const page = await shopPage();
  await page.click('.side button:text("Open in the workshop")');
  await page.waitForFunction(() => location.hash === '#workshop/linia-invoices-3f2a91c0d1e2');
  assert.equal(await page.evaluate(() => document.body.dataset.view), 'workshop');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_projects'));
  // a session from before project ids: no button
  const p2 = await open({ sheets: [{ ...SHOP, workshop: { ...SHOP.workshop, project_id: '' } }] });
  assert.equal(await p2.locator('.side button:text("Open in the workshop")').count(), 0);
});

/* Browse Task 18: Settings, Browse and Logins */
const LOGINS = [
  { id: 'l1', name: 'Linia (Ana)', home: 'linia.test', domains: ['auth.linia.test', 'linia.test'], last_used: 1797000000, crew: true, outside: false, broken: null },
  { id: 'l2', name: 'Other (Ion)', home: 'other.test', domains: ['other.test'], last_used: null, crew: false, outside: true, broken: "Can't be opened any more. Sign in again." },
];
const NO_KEYRING = 'Saved logins need a desktop keyring, such as GNOME Keyring. Browse still works signed out.';
const ABOUT = { mode: 'everything', browser: 'Chromium 159.0.7413.0', found: true };
const openBrowse = (tab, replies = {}) => open({ hash: `#settings/${tab}`, replies: { settings: SETTINGS, logins: LOGINS, browse_about: ABOUT, ...replies } });
const rows = page => page.locator('.settings-page .logins-list .login-row');

test('settings_browse_names_the_browser_and_the_switch', async () => {
  const page = await openBrowse('browse');
  await page.waitForFunction(() => document.querySelector('.settings-page .uses')?.textContent);
  assert.equal(await page.locator('.settings-page .tabs [aria-current]').innerText(), 'Browse');
  assert.equal(await page.locator('.settings-page .uses').innerText(), 'Uses Chromium 159.0.7413.0');
  const modes = page.locator('.settings-page .browse-mode button');
  assert.deepEqual(await modes.allInnerTexts(), ['Ask for everything', 'Ask for risky']);
  assert.equal(await page.locator('.settings-page .browse-mode [aria-pressed="true"]').innerText(), 'Ask for everything');
  await page.evaluate(a => { window.__replies = { browse_about: { ...a, mode: 'risky' } }; }, ABOUT);
  await modes.nth(1).click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'browse_mode' && c[1].mode === 'risky'));
  await page.waitForFunction(() => document.querySelector('.settings-page .browse-mode [aria-pressed="true"]')?.textContent === 'Ask for risky');
  // no browser: one line says what to do, and no switch to press
  await page.evaluate(a => { window.__replies = { browse_about: { ...a, browser: null, found: false } }; }, ABOUT);
  await page.click('.settings-page .tabs [data-tab="general"]');
  await page.click('.settings-page .tabs [data-tab="browse"]');
  await page.waitForFunction(() => /^Needs a browser/.test(document.querySelector('.settings-page .uses').textContent));
  assert.equal(await page.locator('.settings-page .uses').innerText(), 'Needs a browser. Install Chromium, Chrome, Brave or Vivaldi, then open this page again.');
  // the switch is remembered for when there is one
  assert.ok(await page.locator('.settings-page .browse-mode').isVisible());
});

test('settings_logins_rows_switches_remove_confirm', async () => {
  const page = await openBrowse('logins', { login_save: 'Saving cookies for linia.test, auth.linia.test' });
  await rows(page).first().waitFor();
  assert.equal(await rows(page).count(), 2);
  const r = rows(page).first();
  assert.equal(await r.locator('.name').innerText(), 'Linia (Ana)');
  assert.equal(await r.locator('.site').innerText(), 'linia.test');
  assert.equal(await r.locator('.domains').innerText(), 'Cookies for auth.linia.test, linia.test');
  assert.match(await r.locator('.used').innerText(), /^Last used \d{1,2} [A-Z][a-z]+ \d{4}$/);
  assert.equal(await rows(page).nth(1).locator('.used').innerText(), 'Never used');
  assert.equal(await rows(page).nth(1).locator('.broken').innerText(), "Can't be opened any more. Sign in again.");
  // the two switches, each named
  const sw = r.locator('button.sw[role="switch"]');
  assert.equal(await sw.count(), 2);
  assert.deepEqual(await r.locator('.sw-l').allInnerTexts(), ['The crew may use it', 'Outside apps may use it']);
  assert.equal(await sw.nth(0).getAttribute('aria-checked'), 'true');
  assert.equal(await sw.nth(1).getAttribute('aria-checked'), 'false');
  await page.screenshot({ path: `${SHOTS}/app-settings-logins.png` });
  await sw.nth(0).click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'login_set'));
  assert.deepEqual((await calls(page, 'login_set'))[0][1], { id: 'l1', crew: false, outside: null });
  await sw.nth(1).click();
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'login_set').length === 2);
  assert.deepEqual((await calls(page, 'login_set'))[1][1], { id: 'l1', crew: null, outside: true });
  // Sign in again: the same site and name, replacing this login once saved
  await r.locator('button.again').click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'login_add'));
  assert.deepEqual((await calls(page, 'login_add'))[0][1], { site: 'linia.test', name: 'Linia (Ana)', again: 'l1' });
  const signing = page.locator('.settings-page .logins-tab .signing');
  await signing.waitFor();
  assert.equal(await signing.locator('.say').innerText(), 'Sign in to linia.test in the desk window. Wilco does not see what you type. Press Save this login when you are in.');
  await signing.locator('button', { hasText: 'Save this login' }).click();
  await page.waitForFunction(() => document.querySelector('.settings-page .said').textContent === 'Saving cookies for linia.test, auth.linia.test');
  assert.ok(await signing.isHidden());
  // Remove asks first, in words that say what stays; it is a plain button, not red: nothing is live
  assert.equal(await r.locator('button.remove').getAttribute('class'), 'b-btn b-secondary remove');
  await r.locator('button.remove').click();
  const box = page.locator('.settings-page .remove-confirm');
  assert.equal(await box.locator('p').innerText(), 'Remove the Linia (Ana) login? Wilco forgets it. The site still has you signed in until you sign out there.');
  await box.locator('button', { hasText: 'Keep it' }).click();
  assert.ok(await box.isHidden());
  assert.equal((await calls(page, 'login_remove')).length, 0);
  await r.locator('button.remove').click();
  await box.locator('button', { hasText: 'Remove it' }).click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'login_remove'));
  assert.deepEqual((await calls(page, 'login_remove'))[0][1], { id: 'l1' });
  // Add a login, from here too
  await page.click('.settings-page .logins-tab button.add-login');
  await page.fill('.settings-page .logins-tab form.add input.site', 'other.test');
  await page.fill('.settings-page .logins-tab form.add input.name', 'Other (Ion)');
  await page.click('.settings-page .logins-tab form.add button[type="submit"]');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'login_add').length === 2);
  assert.deepEqual((await calls(page, 'login_add'))[1][1], { site: 'other.test', name: 'Other (Ion)', again: null });
  await signing.locator('button', { hasText: 'Cancel' }).click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'login_cancel'));
});

test('no_keyring_says_why_and_offers_nothing', async () => {
  const page = await openBrowse('logins', { logins: { error: NO_KEYRING } });
  await page.waitForFunction(t => document.querySelector('.settings-page .logins-tab .why')?.textContent === t, NO_KEYRING);
  assert.equal(await rows(page).count(), 0);
  assert.ok(await page.locator('.settings-page .logins-tab button.add-login').isHidden());
});

test('settings_login_names_are_text_only', async () => {
  const BAD = '<img src=x onerror="window.__pwned=1">';
  const page = await openBrowse('logins', { logins: [{ ...LOGINS[0], name: BAD, home: BAD, domains: [BAD] }] });
  await rows(page).first().waitFor();
  assert.equal(await rows(page).first().locator('.name').textContent(), BAD);
  assert.equal(await page.locator('.settings-page .logins-list img').count(), 0);
  await rows(page).first().locator('button.remove').click();
  assert.match(await page.locator('.settings-page .remove-confirm p').textContent(), /^Remove the <img/);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});
