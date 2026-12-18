// The dropdown page, driven in a real browser with the app's commands stubbed.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright-core';

const ROOT = path.resolve(import.meta.dirname, '../dropdown');
// screenshots go to a scratch folder
const SHOTS = path.resolve(import.meta.dirname, 'shots');
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.woff2': 'font/woff2', '.webp': 'image/webp' };
let server, browser, url;

before(async () => {
  server = http.createServer((req, res) => {
    const f = path.join(ROOT, decodeURIComponent(new URL(req.url, 'http://x').pathname === '/' ? '/index.html' : new URL(req.url, 'http://x').pathname));
    if (!f.startsWith(ROOT) || !fs.existsSync(f)) { res.writeHead(404); return res.end(); }
    res.writeHead(200, { 'Content-Type': TYPES[path.extname(f)] || 'application/octet-stream' });
    fs.createReadStream(f).pipe(res);
  }).listen(0, '127.0.0.1');
  await new Promise(r => server.once('listening', r));
  url = `http://127.0.0.1:${server.address().port}/`;
  browser = await chromium.launch();
  fs.mkdirSync(SHOTS, { recursive: true });
});
after(async () => { await browser?.close(); server?.close(); });

/** A page with the app's commands stubbed. `script.status` is the status list
 * returned in order (last one repeats); `script.pieces` is what `ask` plays. */
async function open(script) {
  const page = await browser.newPage({ viewport: script.viewport ?? { width: 1280, height: 800 } });
  await page.emulateMedia({ reducedMotion: script.reduce ? 'reduce' : 'no-preference' });
  await page.addInitScript(s => {
    // frames asked for, so a test can see that nothing runs at rest
    window.__raf = 0;
    const raf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = cb => { window.__raf++; return raf(cb); };
    window.__calls = [];
    window.__ch = {};
    let n = 0;
    class Channel { constructor() { this.onmessage = () => {}; } }
    window.__TAURI__ = { event: { listen: async (name, cb) => { window.__events = { ...window.__events, [name]: cb }; return () => {}; } },
      core: { Channel, invoke: async (cmd, args) => {
      window.__calls.push([cmd, args]);
      if (cmd === 'status') return window.__status ?? s.status[Math.min(n++, s.status.length - 1)];
      // the app pushes the engine's state when it changes; here the script's list plays out
      if (cmd === 'watch_now') {
        window.__ch.now = args.on;
        let last = null;
        setInterval(() => {
          const st = window.__status ?? s.status[Math.min(n++, s.status.length - 1)];
          if (JSON.stringify(st) !== last) { last = JSON.stringify(st); args.on.onmessage({ engine: st }); }
        }, 200);
        return null;
      }
      if (cmd === 'ask') {
        if (window.__replies?.ask?.error) throw window.__replies.ask.error;
        window.__ch.voice = args.voice;
        window.__ch.ask = args.on;
        s.pieces.forEach((p, i) => setTimeout(() => args.on.onmessage(p), 60 * (i + 1)));
        return s.model ?? 'minicpm5-15b-a2.5b';
      }
      if (args && args.on) window.__ch[cmd] = args.on;
      // a test holds a call open until it calls window.__release()
      if (window.__hold === cmd) await new Promise(r => { window.__release = r; });
      // replies are plain data (they cross into the page as JSON):
      // { error } throws, and `plan` is looked up by repo
      // window.__replies changes a reply while the test runs
      let r = cmd in (window.__replies || {}) ? window.__replies[cmd] : (s.replies || {})[cmd];
      if (cmd === 'plan' && r) r = r[args.repo];
      if (cmd === 'read_document' && r) r = r[args.path];
      if (cmd === 'fetch_page' && r) r = r[args.url];
      if (r && r.error) throw r.error;
      return r ?? null;
    } } };
  }, script);
  await page.goto(url);
  return page;
}

const READY = { status: [{ kind: 'Ready' }], pieces: [] };
const words = (...w) => w.map(t => ({ kind: 'Words', text: t }));
const calls = (page, cmd) => page.evaluate(c => window.__calls.filter(x => x[0] === c), cmd);
// the lasting choice, Ask or Draw: the Draw button, pressed with the box empty
const choose = async (page, m) => { if (await page.getAttribute('.card', 'data-mode') !== m) await page.click('#draw'); };
// the card is live while anything is being done: the wing flies
const isLive = page => page.evaluate(() => document.querySelector('.card').classList.contains('live'));

test('rest state shows one box and Ready', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  assert.equal(await page.locator('textarea#q').count(), 1);
  assert.equal(await page.locator('#q').getAttribute('placeholder'), 'Ask anything');
  assert.equal(await page.getAttribute('.card', 'data-mode'), 'ask');
  assert.equal(await page.locator('.pick, .picks, #guess').count(), 0, 'no Ask and Draw buttons');
  assert.equal(await isLive(page), false);
  for (const [id, label] of [['models', 'Models'], ['full', 'Open the full app']]) {
    const b = page.locator(`header.h button#${id}.hb`);
    assert.equal(await b.getAttribute('aria-label'), label);
    const box = await b.boundingBox();
    assert.deepEqual([box.width, box.height], [28, 28], id);
  }
  assert.equal(await page.locator('header.h svg#wing.wing').count(), 1);
  assert.ok(await page.locator('#send').isDisabled(), 'nothing to send yet');
  await page.fill('#q', 'hi');
  assert.ok(await page.locator('#send').isEnabled());
  await page.screenshot({ path: `${SHOTS}/dropdown-rest.png` });
});

test('typing and Enter streams words in order', async () => {
  const page = await open({ ...READY, pieces: [...words('The sky ', 'is orange.'), { kind: 'Done' }] });
  await page.fill('#q', 'Why is the sky orange?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.me').innerText(), 'Why is the sky orange?');
  assert.equal(await page.locator('.answer').innerText(), 'The sky is orange.');
  const [[, args]] = await calls(page, 'ask');
  assert.deepEqual(args.messages, [['user', 'Why is the sky orange?']]);
  assert.equal(await page.inputValue('#q'), '');
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${SHOTS}/dropdown-answered.png` });
});

test('a follow up carries the conversation', async () => {
  const page = await open({ ...READY, pieces: [...words('Blue.'), { kind: 'Done' }] });
  for (const q of ['First?', 'Second?']) {
    await page.fill('#q', q);
    await page.press('#q', 'Enter');
    await page.waitForFunction(n => window.__calls.filter(c => c[0] === 'ask').length === n && document.querySelector('.card').dataset.state === 'answered', q === 'First?' ? 1 : 2);
  }
  const asks = await calls(page, 'ask');
  assert.deepEqual(asks[1][1].messages, [['user', 'First?'], ['assistant', 'Blue.'], ['user', 'Second?']]);
});

test('thinking shows Thinking, then the words', async () => {
  const page = await open({ ...READY, pieces: [{ kind: 'Thinking', text: 'Hmm' }, { kind: 'Thinking', text: '.' }, ...words('Done thinking.'), { kind: 'Done' }] });
  await page.fill('#q', 'Hard one');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Thinking")');
  await page.screenshot({ path: `${SHOTS}/dropdown-thinking.png` });
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.answer').innerText(), 'Done thinking.');
});

test('the answer is text, never HTML', async () => {
  const page = await open({ ...READY, pieces: [...words('<img src=x onerror="window.__pwned=1">'), { kind: 'Done' }] });
  await page.fill('#q', 'x');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.answer img').count(), 0);
  assert.equal(await page.locator('.answer').innerText(), '<img src=x onerror="window.__pwned=1">');
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});

test('Stop keeps the words and lands the wing', async () => {
  const many = words(...Array.from({ length: 40 }, (_, i) => `w${i} `));
  const page = await open({ ...READY, pieces: [...many, { kind: 'Done' }] });
  await page.fill('#q', 'Long one');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => document.querySelector('.answer').textContent.length > 6);
  await page.screenshot({ path: `${SHOTS}/dropdown-asking.png` });
  assert.equal(await isLive(page), true, 'live while it answers');
  assert.ok(!(await page.locator('#send').isVisible()), 'the send slot is Stop now');
  await page.click('button#stop');
  assert.equal((await calls(page, 'stop')).length, 1);
  await page.waitForSelector('.card[data-state="answered"]');
  assert.ok((await page.locator('.answer').innerText()).startsWith('w0'));
  assert.equal(await isLive(page), false);
  assert.ok(await page.locator('#voice').isVisible(), 'the round button is back, empty: talk out loud');
});

test('Esc and a click outside hide the panel', async () => {
  const page = await open(READY);
  await page.press('#q', 'Escape');
  await page.mouse.click(40, 700);
  assert.equal((await calls(page, 'hide_panel')).length, 2);
  await page.click('.field');
  assert.equal((await calls(page, 'hide_panel')).length, 2);
});

test('getting ready holds the question until ready', async () => {
  const st = [{ kind: 'Starting', text: 'Downloading the engine, 12 of 647 MB' }];
  const page = await open({ status: [...st, ...st, ...st, ...st, { kind: 'Ready' }], pieces: [...words('Hi.'), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Getting ready")');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Downloading the engine, 12 of 647 MB');
  await page.screenshot({ path: `${SHOTS}/dropdown-getting-ready.png` });
  await page.fill('#q', 'Early question');
  await page.press('#q', 'Enter');
  assert.equal((await calls(page, 'ask')).length, 0);
  await page.waitForSelector('.card[data-state="answered"]', { timeout: 8000 });
  assert.equal(await page.locator('.answer').innerText(), 'Hi.');
});

test('a failed start says why in plain words', async () => {
  const page = await open({ status: [{ kind: 'Failed', text: 'No models found in /home/x/models.' }], pieces: [] });
  await page.waitForSelector('.foot .state:text("Could not start")');
  assert.equal(await page.locator('.foot .detail').innerText(), 'No models found in /home/x/models.');
});

test('a failed answer leaves no lone question in the conversation', async () => {
  const page = await open({ ...READY, pieces: [{ kind: 'Failed', text: 'The engine is not running.' }] });
  await page.fill('#q', 'First?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  await page.fill('#q', 'Second?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  const asks = await calls(page, 'ask');
  assert.deepEqual(asks[1][1].messages, [['user', 'Second?']]);
});

test('a long conversation is trimmed to whole turns, starting with a question', async () => {
  const page = await open({ ...READY, pieces: [...words('A.'), { kind: 'Done' }] });
  for (let i = 0; i < 12; i++) {
    await page.fill('#q', `Q${i}`);
    await page.press('#q', 'Enter');
    await page.waitForFunction(n => window.__calls.filter(c => c[0] === 'ask').length === n && document.querySelector('.card').dataset.state === 'answered', i + 1);
  }
  const asks = await calls(page, 'ask');
  const last = asks.at(-1)[1].messages;
  assert.equal(last[0][0], 'user');
  assert.equal(last.at(-1)[1], 'Q11');
  assert.ok(last.length <= 19 && last.length % 2 === 1);
  last.forEach(([role], i) => assert.equal(role, i % 2 ? 'assistant' : 'user'));
});

test('the start fits the screen, and an answer grows it within the screen', async () => {
  const page = await open({ ...READY, pieces: [...words('Line. '.repeat(400)), { kind: 'Done' }] });
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.waitForSelector('.foot .state:text("Ready")');
  const rest = await page.locator('.card').boundingBox();
  assert.ok(rest.height < 620, `start fits: card ${rest.height}`);
  assert.ok(rest.y + rest.height <= 720 - 8, `card bottom ${rest.y + rest.height}`);
  await page.fill('#q', 'Long?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  const big = await page.locator('.card').boundingBox();
  assert.ok(big.height > rest.height && big.y + big.height <= 720 - 8, JSON.stringify(big));
});

test('markdown in an answer is formatted, and stays text', async () => {
  const md = 'Hey! A joke:\n\n**Why did the computer go to the doctor?**  \nIt caught a *virus*.\n\n- one `bug`\n- two\n\n```\nlet x = <b>1</b>;\n```\n\n## Done <img src=x onerror="window.__pwned=1">';
  const page = await open({ ...READY, pieces: [...words(md.slice(0, 20), md.slice(20)), { kind: 'Done' }] });
  await page.fill('#q', 'joke');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  const a = page.locator('.answer');
  assert.equal(await a.locator('strong').innerText(), 'Why did the computer go to the doctor?');
  assert.equal(await a.locator('em').innerText(), 'virus');
  assert.equal(await a.locator('li').count(), 2);
  assert.equal(await a.locator('li code').innerText(), 'bug');
  assert.equal(await a.locator('pre').innerText(), 'let x = <b>1</b>;');
  assert.equal(await a.locator('h3').innerText(), 'Done <img src=x onerror="window.__pwned=1">');
  assert.equal(await a.locator('img, b').count(), 0);
  assert.ok(!(await a.innerText()).includes('**'));
  await page.screenshot({ path: `${SHOTS}/dropdown-markdown.png` });
});

/* Models: a board, one line per job, with what is in memory now on top */
const GB = 2 ** 30;
const MB = 2 ** 20;
const choice = (id, size, fit, extra = {}) => ({ id, size, fit, folder: '', speakers: [], default_speaker: null, ...extra });
const MINI = choice('minicpm5-15b-a2.5b', 9.1 * GB, 'Part on the graphics card, slower', { facts: { languages: ['English', 'Chinese'], tools: true, tools_from: 'model card', sees: false, hears: false, speaks: false } });
const LFM = choice('lfm3-1.7b', 1.2 * GB, 'Fits on the graphics card, fast');
const QWEN = choice('qwen3.6-35b-a3b-fast', 21.3 * GB, 'Part on the graphics card, slower', { facts: { languages: [], languages_said: null, tools: true, tools_from: 'model card', sees: true, hears: false, speaks: false } });
const ROLES = {
  roles: [
    { role: 'talk', current: MINI.id, speaker: null, choices: [MINI, LFM] },
    { role: 'talk-spoken', current: null, speaker: null, choices: [MINI, LFM] },
    { role: 'quick', current: LFM.id, speaker: null, choices: [LFM, MINI] },
    { role: 'talk-careful', current: QWEN.id, speaker: null, choices: [QWEN, MINI] },
    { role: 'see', current: QWEN.id, speaker: null, choices: [QWEN] },
    { role: 'listen', current: 'cohere-transcribe-nano', speaker: null, choices: [choice('cohere-transcribe-nano', 410 * MB, 'Runs on the processor')] },
    { role: 'voice', current: 'Kokoro-82M-F32', speaker: null, choices: [
      choice('Kokoro-82M-F32', 258 * MB, 'Runs on the processor', { folder: 'Kokoro-82M-GGUF', speakers: ['af_heart', 'am_adam', 'bf_emma'], default_speaker: 'af_heart' }),
      choice('pocket-tts-en', 203 * MB, 'Runs on the processor', { folder: 'pocket-tts-without-voice-cloning', speakers: ['alba', 'bill_boerst'] })] },
    { role: 'voice-to-voice', current: null, speaker: null, choices: [choice('LFM3-Omni-2B-Q4_K_M', 1.5 * GB, 'Fits on the graphics card, fast')] },
  ],
  tried: [choice('ZONOS3-Mini-Q8_0', 1.9 * GB, 'Runs on the processor', { folder: 'ZONOS3-Mini-GGUF', speakers: ['Savannah_en-American_F_1'], default_speaker: 'Savannah_en-American_F_1' })],
};
const SHELF = {
  roles: ROLES,
  models: [
    { id: MINI.id, size: MINI.size, roles: ['talk'], state: { kind: 'Loaded' }, inputs: [], context: 16384 },
    { id: QWEN.id, size: QWEN.size, roles: ['see', 'talk-careful'], state: { kind: 'Unloaded' }, inputs: ['image'], context: 16384 },
    { id: LFM.id, size: LFM.size, roles: ['quick'], state: { kind: 'Unloaded' }, inputs: [], context: 32768 },
  ],
};
const unload = id => ({ label: 'Unload', cmd: 'unload', id });
const RUN = {
  mini: { kind: 'model', id: MINI.id, name: `${MINI.id}, answers what you type`, state: 'Ready', progress: null, text: 'Ready, 1.0 GB on the graphics card, 8.0 GB in memory', gpu: 1 * GB, ram: 8 * GB, act: unload(MINI.id) },
  lfm: { kind: 'model', id: LFM.id, name: `${LFM.id}, quick answers`, state: 'Loading', progress: 0.42, text: 'Loading, 42%', gpu: 0, ram: 0, act: unload(LFM.id) },
  qwen: { kind: 'model', id: QWEN.id, name: `${QWEN.id}, careful answers`, state: 'Asleep', progress: null, text: 'Asleep, its memory let go; it wakes when asked', gpu: 0, ram: 0, act: unload(QWEN.id) },
  dl: { kind: 'download', id: 'models', name: 'Downloading LFM3 1.7B', state: 'Downloading', progress: 0.48, text: '310/650 MB, 10 MB/s, 34 s left', gpu: 0, ram: 0, act: { label: 'Stop', cmd: 'stop_download', id: 'models' } },
};
const MEMORY = { ram_used: 12 * GB, ram_total: 31 * GB, gpu_used: 1.4 * GB, gpu_total: 4 * GB };
const NOW = { engine: { kind: 'Ready' }, running: [RUN.mini, RUN.lfm, RUN.qwen], missing: [], memory: MEMORY, using: [] };
const push = (page, n) => page.evaluate(n => window.__ch.now.onmessage(n), { engine: { kind: 'Ready' }, missing: [], running: [], using: [], ...n });

async function openShelf(extra = {}, script = {}) {
  const page = await open({ ...READY, ...script, replies: { ...SHELF, ...extra } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('button#models');
  await page.click('#jobs');
  await page.waitForSelector('.card[data-view="models"] .board .job');
  return page;
}
const job = (page, role) => page.locator(`.job[data-role="${role}"]`);
const lineOf = async (page, role) => {
  const j = job(page, role);
  return [await j.locator('.model').innerText(), await j.locator('.state').innerText(), await j.locator('.size').innerText()];
};

test('Models is a board: one line per job with its model, what it is doing now, and its size', async () => {
  const page = await openShelf();
  await push(page, NOW);
  await page.waitForSelector('.job[data-role="quick"][data-state="loading"]');
  assert.deepEqual(await page.locator('.job .job-name').allInnerTexts(),
    ['Answers what you type', 'Answers when you talk', 'Quick', 'Careful', 'Reads pictures', 'Writes down speech', 'Reads aloud', 'Hears and answers aloud']);
  assert.deepEqual(await lineOf(page, 'talk'), ['minicpm5-15b', 'in memory', '9.1 GB']);
  assert.deepEqual(await lineOf(page, 'talk-spoken'), ['same as typed', 'in memory', '9.1 GB']);
  assert.deepEqual(await lineOf(page, 'quick'), ['lfm3-1.7b', 'loading 42%', '1.2 GB']);
  assert.deepEqual(await lineOf(page, 'talk-careful'), ['qwen3.6-35b', 'asleep', '21.3 GB']);
  assert.deepEqual(await lineOf(page, 'listen'), ['cohere-transcribe', 'not loaded', '410 MB']);
  assert.deepEqual(await lineOf(page, 'voice'), ['Kokoro-82M', 'not loaded', '258 MB']);
  assert.deepEqual(await lineOf(page, 'voice-to-voice'), ['none chosen', '', '']);
  // the whole name is there for whoever points at it
  assert.equal(await job(page, 'talk').locator('.model').getAttribute('title'), MINI.id);
  assert.equal(await page.locator('.shelf .find, #more').count(), 0, 'getting more lives in the full app');
  await page.screenshot({ path: `${SHOTS}/dropdown-models.png` });
  // live: the next picture changes the line, with nothing asked
  await push(page, { ...NOW, running: [RUN.mini, { ...RUN.lfm, state: 'Ready', progress: null, text: 'Ready' }] });
  await page.waitForSelector('.job[data-role="quick"][data-state="in-memory"]');
  assert.deepEqual(await lineOf(page, 'talk-careful'), ['qwen3.6-35b', 'not loaded', '21.3 GB']);
});

test('a job line opens a chooser with only the models that can do that job: size, where it runs, whether it fits now', async () => {
  const page = await openShelf();
  await push(page, NOW);
  await job(page, 'talk').locator('button.job-line').click();
  assert.equal(await job(page, 'talk').locator('button.job-line').getAttribute('aria-expanded'), 'true');
  const opts = job(page, 'talk').locator('.option');
  assert.deepEqual(await opts.evaluateAll(o => o.map(b => b.dataset.id)), [MINI.id, LFM.id]);
  assert.equal(await opts.nth(0).getAttribute('aria-pressed'), 'true');
  assert.match(await opts.nth(0).innerText(), /9\.1 GB[\s\S]*Part on the graphics card, slower\. In memory now/);
  assert.match(await opts.nth(1).innerText(), /1\.2 GB[\s\S]*Fits on the graphics card, fast\. Fits in free graphics memory now/);
  await page.screenshot({ path: `${SHOTS}/dropdown-models-choose.png` });
  // one chooser at a time
  await job(page, 'see').locator('button.job-line').click();
  assert.equal(await page.locator('.job .options').count(), 1);
  assert.deepEqual(await job(page, 'see').locator('.option').evaluateAll(o => o.map(b => b.dataset.id)), [QWEN.id]);
  // too big for what is free now: says so before it is picked
  await push(page, { ...NOW, memory: { ...MEMORY, gpu_used: 3.9 * GB, ram_used: 30 * GB } });
  await page.waitForFunction(() => /Unload something first/.test(document.querySelector('.job[data-role="see"] .option').textContent));
});

test('picking is instant: the job uses the model and its line shows it at once', async () => {
  const page = await openShelf();
  await push(page, NOW);
  await job(page, 'talk-spoken').locator('button.job-line').click();
  await page.evaluate(roles => { roles.roles[1].current = 'lfm3-1.7b'; window.__replies = { ...(window.__replies || {}), roles }; }, structuredClone(ROLES));
  await job(page, 'talk-spoken').locator(`.option[data-id="${LFM.id}"]`).click();
  assert.deepEqual((await calls(page, 'use_for'))[0][1], { role: 'talk-spoken', id: LFM.id });
  await page.waitForFunction(() => document.querySelector('.job[data-role="talk-spoken"] .model').textContent === 'lfm3-1.7b');
  assert.deepEqual(await lineOf(page, 'talk-spoken'), ['lfm3-1.7b', 'loading 42%', '1.2 GB']);
  // picked: the chooser closes and the line keeps the keys
  assert.equal(await page.locator('.job .options').count(), 0);
  assert.equal(await page.evaluate(() => document.activeElement.closest('.job')?.dataset.role), 'talk-spoken');
});

test('a pick that is refused says why', async () => {
  const page = await openShelf({ use_for: { error: 'lfm3-1.7b cannot do that.' } });
  await job(page, 'talk').locator('button.job-line').click();
  await job(page, 'talk').locator(`.option[data-id="${LFM.id}"]`).click();
  await page.waitForSelector('.foot .detail:text("lfm3-1.7b cannot do that.")');
  assert.equal(await job(page, 'talk').locator('.model').innerText(), 'minicpm5-15b');
});

test('the job being used right now is lit: in use, answering', async () => {
  const page = await openShelf();
  await push(page, { ...NOW, using: [{ role: 'talk', doing: 'answering' }, { role: 'voice', doing: 'reading aloud' }] });
  await page.waitForSelector('.job[data-role="talk"][data-using]');
  assert.equal(await job(page, 'talk').locator('.state').innerText(), 'in use: answering');
  assert.equal(await job(page, 'voice').locator('.state').innerText(), 'in use: reading aloud');
  assert.equal(await page.locator('.job[data-using]').count(), 2);
  await page.screenshot({ path: `${SHOTS}/dropdown-models-in-use.png` });
  await push(page, NOW);
  await page.waitForFunction(() => !document.querySelector('.job[data-using]'));
  assert.equal(await job(page, 'talk').locator('.state').innerText(), 'in memory');
});

test('Now: the graphics card memory, what fills it, Unload each, and a download with Stop', async () => {
  const page = await openShelf();
  await push(page, { ...NOW, running: [RUN.mini, RUN.lfm, RUN.dl] });
  await page.waitForSelector('.now-strip .run[data-kind="download"]');
  assert.match(await page.locator('.now-strip .mem-label').innerText(), /Graphics card memory[\s\S]*1\.4 GB used of 4\.0 GB/);
  assert.equal(await page.locator('.now-strip .seg').count(), 1, 'one model on the card');
  assert.equal(await page.locator('.now-strip .seg').getAttribute('title'), 'minicpm5-15b, 1.0 GB');
  const mini = page.locator(`.now-strip .run[data-id="${MINI.id}"]`);
  assert.equal(await mini.locator('.name').innerText(), 'minicpm5-15b');
  // where its memory is, so it reads against the card's bar
  assert.equal(await mini.locator('.live').innerText(), '1.0 GB on the card, 8.0 GB in memory');
  assert.match(await mini.locator('.meta').textContent(), /^Ready/);
  const dl = page.locator('.now-strip .run[data-kind="download"]');
  assert.match(await dl.innerText(), /LFM3 1\.7B[\s\S]*48%/);
  await page.screenshot({ path: `${SHOTS}/dropdown-running-now.png` });
  await mini.locator('button.act').click();
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: MINI.id }]);
  assert.equal(await mini.locator('button.act').getAttribute('aria-label'), 'Unloading…');
  await dl.locator('button.act').click();
  assert.equal((await calls(page, 'stop_download')).length, 1);
  // nothing in memory: one quiet line; no card: the computer's memory instead
  await push(page, { running: [], memory: { ram_used: 12 * GB, ram_total: 31 * GB, gpu_used: null, gpu_total: null } });
  await page.waitForSelector('.now-strip .run.quiet');
  assert.match(await page.locator('.now-strip .mem-label').innerText(), /^Memory[\s\S]*12\.0 GB used of 31\.0 GB/);
});

test('a missing job says so on its own line, with its one fix there', async () => {
  const fix = { label: 'Get Kokoro, 310 MB', cmd: 'get_model', id: 'kokoro' };
  const page = await openShelf();
  await push(page, { ...NOW, missing: [
    { job: 'Reads aloud', text: 'No voice yet.', fix },
    { job: 'Draws pictures', text: 'The drawing engine is not downloaded yet.', fix: { label: 'Get the drawing engine', cmd: 'get_draw_engine', id: '' } },
  ] });
  await page.waitForSelector('.job[data-role="voice"][data-state="missing"]');
  const v = job(page, 'voice');
  assert.equal(await v.locator('.state').innerText(), 'missing');
  assert.equal(await v.locator('.gap-text').innerText(), 'No voice yet.');
  await v.locator('button.act').click();
  assert.equal((await calls(page, 'get_model'))[0][1].id, 'kokoro');
  assert.equal(await v.locator('button.act').getAttribute('aria-label'), 'Starting…');
  // drawing is not a role, so it gets its own line, last
  const draw = job(page, 'draw');
  assert.equal(await draw.locator('.job-name').innerText(), 'Draws pictures');
  await draw.locator('button.act').click();
  assert.equal((await calls(page, 'get_draw_engine')).length, 1);
  assert.equal(await page.locator('.missing, h3:text("Missing")').count(), 0, 'no separate Missing list');
  await page.screenshot({ path: `${SHOTS}/dropdown-models-missing.png` });
  await push(page, NOW);
  await page.waitForFunction(() => !document.querySelector('.job[data-state="missing"]'));
  assert.equal(await job(page, 'draw').count(), 0);
});

test('by keyboard: arrows move between jobs, Enter opens the chooser, Esc closes it, focus is shown', async () => {
  const page = await openShelf();
  await push(page, NOW);
  const role = () => page.evaluate(() => document.activeElement.closest('.job')?.dataset.role);
  await page.waitForFunction(() => document.activeElement.closest('.job'));
  assert.equal(await role(), 'talk', 'the first job has the keys when Models opens');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  assert.equal(await role(), 'quick');
  await page.keyboard.press('ArrowUp');
  assert.equal(await role(), 'talk-spoken');
  await page.keyboard.press('End');
  assert.equal(await role(), 'voice-to-voice');
  await page.keyboard.press('Home');
  assert.equal(await role(), 'talk');
  const outline = await page.evaluate(() => getComputedStyle(document.activeElement).outlineStyle);
  assert.equal(outline, 'solid', 'focus is visible');
  await page.keyboard.press('Enter');
  assert.equal(await page.evaluate(() => document.activeElement.dataset.id), MINI.id, 'the chooser opens on the one in use');
  await page.keyboard.press('ArrowDown');
  assert.equal(await page.evaluate(() => document.activeElement.dataset.id), LFM.id);
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('.job .options').count(), 0);
  assert.equal(await role(), 'talk');
  assert.ok(await page.locator('.card[data-view="models"]').count(), 'Esc closed only the chooser');
  await page.keyboard.press('Escape');
  assert.ok(await page.locator('#q').isVisible(), 'then Esc goes back to the box');
});

test('eight jobs and what is in memory fit the card with no scrolling, also on a 1280 x 720 screen', async () => {
  for (const viewport of [{ width: 1280, height: 800 }, SMALL]) {
    const page = await openShelf({ panel_place: { bar: 22, x: 1210 } }, { viewport });
    await push(page, { ...NOW, running: [RUN.mini, RUN.lfm, RUN.dl] });
    await page.waitForSelector('.now-strip .run[data-kind="download"]');
    assert.equal(await page.locator('.board .job').count(), 8);
    const b = await page.locator('.card').boundingBox();
    assert.ok(b.height <= 560, `the card is ${b.height} tall`);
    const [h, c] = await page.locator('.board-scroll').evaluate(e => [e.scrollHeight, e.clientHeight]);
    assert.ok(h <= c, `the board scrolls: ${h} in ${c}`);
    if (viewport === SMALL) await page.screenshot({ path: `${SHOTS}/dropdown-models-small-screen.png` });
  }
});

test('Open in the full app goes to This computer, where getting more lives', async () => {
  const page = await openShelf();
  const toApp = page.locator('.card button[aria-label*="full app"]').filter({ visible: true });
  assert.equal(await toApp.count(), 1, 'one way to the full app on Models, not two');
  await page.click('#shelf-full');
  assert.deepEqual((await calls(page, 'open_sheets'))[0][1], { view: 'computer' });
  // back at the box, the header's own button: the full app opens as it is; Sessions opens that view
  await page.click('#back');
  assert.equal(await toApp.count(), 1);
  await page.click('header.h #full');
  assert.equal((await calls(page, 'open_sheets'))[1][1], undefined);
  await page.click('.foot #sheets');
  assert.deepEqual((await calls(page, 'open_sheets'))[2][1], { view: 'sessions' });
});

test('the voice chooser: voices with their speakers in plain words, and Hear it', async () => {
  const page = await openShelf();
  await job(page, 'voice').locator('button.job-line').click();
  const v = job(page, 'voice');
  assert.deepEqual(await v.locator('.option .name').allInnerTexts(), ['Kokoro-82M-GGUF', 'pocket-tts-without-voice-cloning']);
  assert.match(await v.locator('.option').first().innerText(), /258 MB[\s\S]*Runs on the processor\. 3 speakers/);
  assert.deepEqual(await v.locator('select.speaker option').allInnerTexts(), ['Heart, American woman', 'Adam, American man', 'Emma, British woman']);
  assert.equal(await v.locator('select.speaker').inputValue(), 'af_heart');
  assert.equal(await page.locator('label[for="speaker-board"]').innerText(), 'Speaker');
  await page.screenshot({ path: `${SHOTS}/dropdown-roles-voice.png` });
  await page.evaluate(roles => { roles.roles[6].speaker = 'bf_emma'; window.__replies = { ...(window.__replies || {}), roles }; }, structuredClone(ROLES));
  await v.locator('select.speaker').selectOption('bf_emma');
  assert.deepEqual((await calls(page, 'use_voice'))[0][1], { id: 'Kokoro-82M-F32', speaker: 'bf_emma' });
  assert.equal((await calls(page, 'hear_voice')).length, 0, 'nothing plays until Hear it');
  await page.waitForFunction(() => document.querySelector('.job[data-role="voice"] .model').title === 'Kokoro-82M-GGUF, Emma, British woman');
  await v.locator('button[aria-label="Hear it"]').click();
  const [[, args]] = await calls(page, 'hear_voice');
  assert.deepEqual([args.id, args.speaker], ['Kokoro-82M-F32', 'bf_emma']);
  await page.evaluate(() => window.__ch.hear_voice.onmessage({ kind: 'Speaking' }));
  await page.waitForSelector('.foot .state:text("Speaking")');
  await page.evaluate(() => window.__ch.hear_voice.onmessage({ kind: 'Done' }));
  await page.waitForSelector('.foot .state:text("Ready")');
  await v.locator('.option[data-id="pocket-tts-en"]').click();
  assert.deepEqual((await calls(page, 'use_voice'))[1][1], { id: 'pocket-tts-en', speaker: null });
});

test('a new picture of the machine never takes the keys from the voice chooser', async () => {
  const page = await openShelf();
  await push(page, NOW);
  await job(page, 'voice').locator('button.job-line').click();
  for (const sel of ['select.speaker', 'button.hear', '.option-row[data-id="ZONOS3-Mini-Q8_0"] button']) {
    await job(page, 'voice').locator(sel).focus();
    await push(page, { ...NOW, memory: { ...MEMORY, ram_used: Math.random() * GB } });
    await page.waitForTimeout(100);
    assert.ok(await page.evaluate(s => document.activeElement.matches(s), sel), `${sel} keeps the keys`);
  }
  // when the keys leave, the board catches up
  await push(page, { ...NOW, running: [RUN.mini, { ...RUN.lfm, state: 'Ready', progress: null }] });
  await job(page, 'talk').locator('button.job-line').focus();
  await page.waitForSelector('.job[data-role="quick"][data-state="in-memory"]');
});

test('for answering jobs, the model in memory steps off for the new one: what it frees counts', async () => {
  const page = await openShelf();
  await push(page, { ...NOW, running: [{ ...RUN.mini, gpu: 3.5 * GB, ram: 1 * GB }], memory: { ...MEMORY, gpu_used: 3.9 * GB, ram_used: 30 * GB } });
  await job(page, 'quick').locator('button.job-line').click();
  assert.match(await job(page, 'quick').locator(`.option[data-id="${LFM.id}"]`).innerText(), /Fits now, in place of minicpm5-15b/);
});

test('a voice tried on this computer is copied in with one press, its size shown first', async () => {
  const page = await openShelf();
  await job(page, 'voice').locator('button.job-line').click();
  const tried = job(page, 'voice').locator('.option-row[data-id="ZONOS3-Mini-Q8_0"]');
  assert.equal(await tried.locator('button').getAttribute('aria-label'), 'Use, 1.9 GB', 'its size in its label, before it is pressed');
  assert.match(await job(page, 'voice').innerText(), /the original stays/);
  await tried.locator('button').click();
  assert.deepEqual((await calls(page, 'copy_voice'))[0][1], { id: 'ZONOS3-Mini-Q8_0' });
});

test('the board is read again each time Models opens, so a choice made is still there', async () => {
  const page = await openShelf();
  await page.click('#back');
  await page.evaluate(roles => { roles.roles[6].current = 'pocket-tts-en'; window.__replies = { ...(window.__replies || {}), roles }; }, structuredClone(ROLES));
  await page.click('button#models');
  await page.click('#jobs');
  await page.waitForFunction(() => document.querySelector('.job[data-role="voice"] .model').textContent === 'pocket-tts');
  assert.ok((await calls(page, 'roles')).length >= 2);
});

test('a model loading by itself shows live on its line and in the footer', async () => {
  const page = await openShelf();
  await page.waitForFunction(() => window.__ch.watch_models);
  await page.evaluate(() => window.__ch.watch_models.onmessage({ id: 'lfm3-1.7b', state: { kind: 'Loading', progress: 0.4 } }));
  assert.equal(await job(page, 'quick').locator('.state').innerText(), 'loading 40%');
  assert.equal(await page.locator('.foot .detail').innerText(), 'lfm3-1.7b, 40%');
  assert.equal(await isLive(page), true);
  await page.screenshot({ path: `${SHOTS}/dropdown-models-loading.png` });
  await page.evaluate(() => window.__ch.watch_models.onmessage({ id: 'lfm3-1.7b', state: { kind: 'Loaded' } }));
  assert.equal(await job(page, 'quick').locator('.state').innerText(), 'in memory');
  assert.equal(await isLive(page), false);
});

test('names and errors from the computer go on the board as text', async () => {
  const bad = '<img src=x onerror="window.__pwned=1">';
  const roles = structuredClone(ROLES);
  roles.roles[0].current = bad;
  roles.roles[0].choices = [choice(bad, GB, bad)];
  const page = await openShelf({ roles });
  await push(page, { line: { state: 'Could not load', detail: bad, level: 'fail', text: bad }, running: [{ ...RUN.mini, id: bad, name: bad, state: 'Failed', text: bad, act: { label: 'Try again', cmd: 'load', id: bad } }], missing: [{ job: 'Reads aloud', text: bad, fix: null }] });
  await page.waitForSelector('.now-strip .run[data-state="Failed"]');
  await job(page, 'talk').locator('button.job-line').click();
  assert.equal(await page.locator('.shelf img, .foot img:not(.face)').count(), 0);
  assert.equal(await job(page, 'talk').locator('.model').getAttribute('title'), bad);
  assert.equal(await job(page, 'voice').locator('.gap-text').innerText(), bad);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});

test('under the answer: which model wrote it', async () => {
  const page = await open({ ...READY, model: 'lfm3-1.7b', pieces: [...words('Hi.'), { kind: 'Done' }] });
  await page.fill('#q', 'hi');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.foot .detail').innerText(), 'lfm3-1.7b');
});

test('New starts a fresh conversation, the way out of one grown too long', async () => {
  const page = await open({ ...READY, pieces: [...words('Hi.'), { kind: 'Done' }] });
  await page.fill('#q', 'first');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  await page.click('#fresh');
  // the app is told: what the conversation held goes with it (Go on and Again keep it)
  assert.equal((await calls(page, 'new_conversation')).length, 1);
  assert.equal(await page.locator('.card').getAttribute('data-state'), 'rest');
  assert.equal(await page.locator('.answer').innerText(), '');
  assert.ok(await page.evaluate(() => document.activeElement.id === 'q'));
  await page.fill('#q', 'second');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  assert.deepEqual((await calls(page, 'ask'))[1][1].messages, [['user', 'second']]);
});

/* Draw */
// a real PNG made in the page: dark at the top, light at the bottom
const PNG = page => page.evaluate(() => {
  const c = document.createElement('canvas'); c.width = c.height = 32;
  const x = c.getContext('2d'); const g = x.createLinearGradient(0, 0, 0, 32);
  g.addColorStop(0, '#000'); g.addColorStop(1, '#fff'); x.fillStyle = g; x.fillRect(0, 0, 32, 32);
  return c.toDataURL('image/png').split(',')[1];
});
async function drawing(prompt = 'a red fox asleep in the snow') {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await choose(page, 'draw');
  await page.fill('#q', prompt);
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.draw);
  return page;
}
const inkRows = page => page.evaluate(() => {
  // which quarters of the hatching canvas have pen on them
  const c = document.querySelector('#hatch'); const x = c.getContext('2d');
  return [0, 1, 2, 3].map(q => {
    const d = x.getImageData(0, Math.floor(q * c.height / 4), c.width, Math.floor(c.height / 4)).data;
    let n = 0; for (let i = 3; i < d.length; i += 4) if (d[i] > 0) n++;
    return n;
  });
});

test('Draw is a choice: it says what to type', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  assert.equal(await page.locator('.foot .ready').innerText(), 'Ready');
  await page.click('#draw');
  assert.equal(await page.getAttribute('.card', 'data-mode'), 'draw');
  assert.equal(await page.locator('.foot .ready').innerText(), 'Ready to draw');
  assert.equal(await page.getAttribute('#q', 'placeholder'), 'Describe a picture');
  await page.click('#draw');
  assert.equal(await page.getAttribute('#q', 'placeholder'), 'Ask anything');
});

test('a picture is hatched in pen, row by row, as the steps come', async () => {
  const page = await drawing();
  assert.deepEqual((await calls(page, 'draw'))[0][1].prompt, 'a red fox asleep in the snow');
  assert.equal(await page.locator('.me').innerText(), 'a red fox asleep in the snow');
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Waiting', text: 'Loading the drawing model' }));
  assert.equal(await page.locator('.foot .state').innerText(), 'Drawing');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Loading the drawing model');
  assert.equal(await isLive(page), true);
  const png = await PNG(page);
  await page.evaluate(p => window.__ch.draw.onmessage({ kind: 'Step', done: 2, total: 8, preview: p }), png);
  await page.waitForFunction(() => document.querySelector('.foot .detail').textContent === 'Step 2 of 8');
  await page.waitForTimeout(200);
  const quarter = await inkRows(page);
  assert.ok(quarter[0] > 0, 'the top is hatched');
  assert.equal(quarter[2] + quarter[3], 0, 'the bottom is not yet');
  await page.screenshot({ path: `${SHOTS}/dropdown-drawing.png` });
  await page.evaluate(p => window.__ch.draw.onmessage({ kind: 'Step', done: 8, total: 8, preview: p }), png);
  await page.waitForFunction(() => document.querySelector('.foot .detail').textContent === 'Step 8 of 8');
  await page.waitForTimeout(200);
  const all = await inkRows(page);
  assert.ok(all[0] > all[3], 'dark areas get more pen than light ones');
});

test('done: the picture, saved, with Open and Again', async () => {
  const page = await drawing();
  const png = await PNG(page);
  await page.evaluate(p => window.__ch.draw.onmessage({ kind: 'Done', path: '/home/u/Pictures/Wilco/fox.png', image: p }), png);
  await page.waitForSelector('.card[data-state="drawn"]');
  assert.match(await page.getAttribute('.drawing img', 'src'), /^data:image\/png;base64,/);
  assert.ok(await page.locator('.drawing img').isVisible());
  assert.equal(await page.locator('.foot .state').innerText(), 'Drawn');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Saved in Pictures');
  assert.equal(await isLive(page), false);
  await page.screenshot({ path: `${SHOTS}/dropdown-drawn.png` });
  await page.click('#open');
  assert.deepEqual((await calls(page, 'open_picture'))[0][1], { path: '/home/u/Pictures/Wilco/fox.png' });
  await page.click('#again');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'draw').length === 2);
  assert.equal((await calls(page, 'draw'))[1][1].prompt, 'a red fox asleep in the snow');
});

test('only the last 3 pictures stay pictures; older ones are a line that opens the saved file', async () => {
  const page = await drawing('picture 1');
  const png = await PNG(page);
  for (let i = 1; i <= 5; i++) {
    if (i > 1) { await page.fill('#q', `picture ${i}`); await page.press('#q', 'Enter'); }
    await page.waitForFunction(k => window.__calls.filter(c => c[0] === 'draw').length === k, i);
    await page.evaluate(([p, k]) => window.__ch.draw.onmessage({ kind: 'Done', path: `/p/${k}.png`, image: p }), [png, i]);
    await page.waitForSelector('.card[data-state="drawn"]');
  }
  // the newest is on the turn, 3 of the 4 above it are still pictures
  assert.equal(await page.locator('.past .picture img').count(), 3);
  assert.equal(await page.locator('.past img[src^="data:"]').count(), 3);
  const old = page.locator('.past .picture-line');
  assert.equal(await old.count(), 1);
  assert.match(await old.innerText(), /Picture: picture 1/);
  await old.locator('button').click();
  assert.deepEqual((await calls(page, 'open_picture'))[0][1], { path: '/p/1.png' });
});

test('a picture that fails says why, and Stop stops it', async () => {
  const page = await drawing();
  await page.click('#stop');
  assert.equal((await calls(page, 'stop_draw')).length, 1);
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.waitForSelector('.card[data-state="drawn"]');
  assert.equal(await page.locator('.foot .state').innerText(), 'Not drawn');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Stopped.');
  assert.ok(!(await page.locator('.drawing img').isVisible()));
  assert.ok(!(await page.locator('#open').isVisible()));
  assert.equal(await page.getAttribute('.card', 'data-fail'), null, 'a drawing the person stopped is not a failure');
  assert.notEqual(await page.locator('.foot .state').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
});

test('what was heard goes when a typed question or picture starts', async () => {
  const page = await talking(PARIS);
  await heard(page, 'Capital of France?');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.heard').textContent(), 'Capital of France?');
  await page.click('#hangup');
  await page.fill('#q', 'And Spain?');
  await page.press('#q', 'Enter');
  assert.equal(await page.locator('.heard').textContent(), '');
  await choose(page, 'draw');
  await page.waitForSelector('.card[data-state="answered"]');
  await page.evaluate(() => { document.querySelector('.heard').textContent = 'old words'; });
  await page.fill('#q', 'a fox');
  await page.press('#q', 'Enter');
  assert.equal(await page.locator('.heard').textContent(), '');
});

test('a damaged preview frame is skipped, the drawing goes on', async () => {
  const page = await drawing();
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Step', done: 1, total: 8, preview: 'not a picture' }));
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Step', done: 2, total: 8, preview: null }));
  await page.waitForFunction(() => document.querySelector('.foot .detail').textContent === 'Step 2 of 8');
});

/* where the card opens: under the bar, under the click, never off screen, never the whole height */
const SMALL = { width: 1280, height: 720 };   // a 1920 x 1080 laptop at 1.5
test('opens just under the bar, beneath where it was clicked', async () => {
  const page = await open({ ...READY, viewport: SMALL, replies: { panel_place: { bar: 22, x: 1210 } } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'panel_place'));
  await page.waitForTimeout(100);
  const b = await page.locator('.card').boundingBox();
  assert.equal(Math.round(b.y), 22 + 8, 'a small gap under the bar');
  assert.ok(b.x + b.width <= 1280 - 8, 'fully on screen');
  assert.ok(b.x <= 1210 && 1210 <= b.x + b.width, 'under the click');
});

test('opened from a key it sits at the right, under the bar', async () => {
  const page = await open({ ...READY, viewport: SMALL, replies: { panel_place: { bar: 22, x: null } } });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'panel_place'));
  await page.waitForTimeout(100);
  const b = await page.locator('.card').boundingBox();
  assert.equal(Math.round(b.y), 30);
  assert.equal(Math.round(b.x + b.width), 1280 - 8);
});

test('a question waiting for the engine is dropped when a picture is asked for instead', async () => {
  const page = await open({ status: [{ kind: 'Starting', text: 'Starting the engine' }], pieces: [] });
  await page.fill('#q', 'what is a fox?');
  await page.press('#q', 'Enter');
  await choose(page, 'draw');
  await page.fill('#q', 'a red fox asleep in the snow');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'draw'));
  await page.evaluate(() => { window.__status = { kind: 'Ready' }; });
  await page.waitForTimeout(1500);
  assert.equal((await calls(page, 'ask')).length, 0, 'the old question is not sent over the drawing');
  assert.equal(await page.locator('.me').innerText(), 'a red fox asleep in the snow');
});

/* never a dead end: every view has a plain way back, and Esc steps back before it closes */
test('Models has a Back at the top that returns to the box', async () => {
  const page = await open({ ...READY, replies: SHELF });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('button#models');
  await page.click('#jobs');
  await page.waitForSelector('.shelf .job');
  assert.ok(await page.locator('#back').isVisible(), 'a Back at the top');
  assert.ok(!(await page.locator('button#models').isVisible()), 'no second, confusing way');
  await page.click('#back');
  assert.ok(await page.locator('#q').isVisible(), 'the box is back');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q');
  assert.ok(await page.locator('button#models').isVisible());
});

test('Esc steps back one view at a time and closes only from the box', async () => {
  const page = await open({ ...READY, replies: SHELF });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('button#models');
  await page.click('#jobs');
  await page.waitForSelector('.board .job');
  await page.locator('.job[data-role="talk"] button.job-line').click();
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('.job .options').count(), 0, 'first the chooser closes');
  assert.ok(await page.locator('.shelf').isVisible());
  await page.keyboard.press('Escape');
  assert.ok(await page.locator('#q').isVisible());
  assert.equal((await calls(page, 'hide_panel')).length, 0, 'not closed while stepping back');
  await page.keyboard.press('Escape');
  assert.equal((await calls(page, 'hide_panel')).length, 1);
});

/* Recordings: a path given in the box, or a file dropped on the panel, is written down, whatever is chosen */
async function writing(path = '/home/u/Videos/my talk.mp4', pick = null) {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  if (pick) await choose(page, pick.toLowerCase());
  await page.fill('#q', path);
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'listen_file'));
  return page;
}

test('a recording whose path is pasted is written down, piece by piece, with no button for it', async () => {
  const p = await writing();
  assert.equal((await calls(p, 'listen_file'))[0][1].path, '/home/u/Videos/my talk.mp4');
  assert.equal(await p.locator('.me').innerText(), 'my talk.mp4');
  assert.equal(await p.locator('.foot .state').innerText(), 'Writing down');
  assert.equal(await p.locator('.foot .detail').innerText(), 'my talk.mp4');
  assert.equal(await isLive(p), true);
  await p.evaluate(() => window.__ch.listen_file.onmessage({ kind: 'Piece', done: 2, total: 3 }));
  assert.equal(await p.locator('.foot .detail').innerText(), 'my talk.mp4, piece 2 of 3');
  await p.evaluate(() => window.__ch.listen_file.onmessage({ kind: 'Done', text: 'Hello <b>there</b>. **Not bold.** ' + 'And more words. '.repeat(200) }));
  await p.waitForSelector('.foot .state:text("Written down")');
  assert.ok((await p.locator('.answer').innerText()).startsWith('Hello <b>there</b>. **Not bold.** And'), 'the words stay plain text');
  assert.equal(await p.evaluate(() => document.querySelector('.sheet').scrollTop), 0, 'long words are shown from their start');
  assert.equal(await p.locator('.answer b').count(), 0);
  assert.equal(await isLive(p), false);
  assert.ok(await p.locator('#fresh').isVisible(), 'New is the way back');
  await p.screenshot({ path: `${SHOTS}/dropdown-listened.png` });
});

test('a recording written down has its own trail, headed by the model that listens', async () => {
  const page = await open({ ...READY, replies: SHELF });
  await page.waitForSelector('#pick:not([hidden])');
  await page.fill('#q', '/home/u/call.mp3');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.listen_file);
  const li = page.locator('.turn:not(.was) .trail .st[data-kind="listen"]');
  assert.equal(await li.getAttribute('class'), 'st now');
  assert.equal(await li.locator('.tile').getAttribute('data-i'), 'ear');
  assert.match(await li.locator('.t').innerText(), /^Listening to call\.mp3$/);
  assert.equal(await page.locator('.turn:not(.was) .who .name').innerText(), 'Cohere Transcribe');
  await page.evaluate(() => window.__ch.listen_file.onmessage({ kind: 'Done', text: 'Hello.' }));
  await page.waitForSelector('.foot .state:text("Written down")');
  assert.match(await page.locator('.turn:not(.was) button.done').innerText(), /^Worked (<1|\d+) s: listened$/);
  await page.locator('.turn:not(.was) button.done').click();
  assert.match(await li.locator('.t').innerText(), /^Listened to call\.mp3$/);
});

test('a file:// address, or a path given in Draw, is written down too; other words stay a question', async () => {
  let p = await writing('file:///home/u/my%20talk.ogg', 'Draw');
  assert.equal((await calls(p, 'listen_file'))[0][1].path, 'file:///home/u/my%20talk.ogg');
  assert.equal(await p.locator('.me').innerText(), 'my talk.ogg');
  assert.equal((await calls(p, 'draw')).length, 0);
  await p.close();
  p = await open({ ...READY, pieces: [...words('Yes.'), { kind: 'Done' }] });
  await p.waitForSelector('.foot .state:text("Ready")');
  for (const q of ['is 1/2 bigger than 1/3?', '/home/u/notes.txt']) {
    await p.fill('#q', q);
    await p.press('#q', 'Enter');
    await p.waitForSelector('.card[data-state="answered"]');
  }
  assert.equal((await calls(p, 'ask')).length, 2);
  assert.equal((await calls(p, 'listen_file')).length, 0);
});

test('a file dropped on the panel is written down', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await page.evaluate(() => window.__events['tauri://drag-drop']({ payload: { paths: ['/home/u/a.ogg'] } }));
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'listen_file'));
  assert.equal((await calls(page, 'listen_file'))[0][1].path, '/home/u/a.ogg');
  assert.equal(await page.locator('.foot .state').innerText(), 'Writing down');
  assert.equal(await page.getAttribute('.card', 'data-mode'), 'ask', 'the choice is left as it was');
});

test('a dropped file whose name cannot be read says so plainly, and nothing is written down', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  // the desktop hands over a name that is not UTF-8 with its unreadable letters replaced
  await page.evaluate(() => window.__events['tauri://drag-drop']({ payload: { paths: ['/home/u/caf\uFFFD.wav'] } }));
  await page.waitForSelector('.foot .state:text("Not written down")');
  assert.match(await page.locator('.foot .detail').innerText(), /name.*rename it/i);
  assert.equal((await calls(page, 'listen_file')).length, 0);
});

test('Stop while writing down asks the app to stop', async () => {
  const p = await writing();
  await p.click('#stop');
  assert.equal((await calls(p, 'stop_listen')).length, 1);
  await p.evaluate(() => window.__ch.listen_file.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await p.waitForSelector('.foot .state:text("Not written down")');
  assert.equal(await p.locator('.foot .detail').innerText(), 'Stopped.');
});

test('a path that is not a file says so plainly', async () => {
  const page = await open({ ...READY, replies: { listen_file: { error: 'There is no file at /nope.mp3.' } } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', '/nope.mp3');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Not written down")');
  assert.equal(await page.locator('.foot .detail').innerText(), 'There is no file at /nope.mp3.');
  assert.equal(await isLive(page), false);
});

test('a recording given while the engine starts waits for it', async () => {
  const page = await open({ status: [{ kind: 'Starting', text: 'Starting the engine' }], pieces: [] });
  await page.fill('#q', '/home/u/a.ogg');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Getting ready")');
  assert.equal((await calls(page, 'listen_file')).length, 0);
  await page.evaluate(() => { window.__status = { kind: 'Ready' }; });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'listen_file'), null, { timeout: 5000 });
});

test('a recording waiting for the engine never takes over a picture asked for after it', async () => {
  const page = await open({ status: [{ kind: 'Starting', text: 'Starting the engine' }], pieces: [] });
  await page.fill('#q', '/home/u/a.ogg');
  await page.press('#q', 'Enter');
  await choose(page, 'draw');
  await page.fill('#q', 'a red fox');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'draw'));
  await page.evaluate(() => { window.__status = { kind: 'Ready' }; });
  await page.waitForTimeout(1500);
  assert.equal((await calls(page, 'listen_file')).length, 0);
  assert.equal(await page.locator('.me').innerText(), 'a red fox');
});

test('the newest request wins: a question given after a waiting recording replaces it', async () => {
  const page = await open({ status: [{ kind: 'Starting', text: 'Starting the engine' }], pieces: [] });
  await page.fill('#q', 'what is a fox?');
  await page.press('#q', 'Enter');
  await page.fill('#q', '/home/u/a.ogg');
  await page.press('#q', 'Enter');
  await page.fill('#q', 'what is a fox?');
  await page.press('#q', 'Enter');
  await page.evaluate(() => { window.__status = { kind: 'Ready' }; });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'), null, { timeout: 5000 });
  await page.waitForTimeout(500);
  assert.equal((await calls(page, 'listen_file')).length, 0);
  assert.equal((await calls(page, 'ask'))[0][1].messages.at(-1)[1], 'what is a fox?');
});

test('a page that starts again makes sure no recording is left on', async () => {
  const page = await open(READY);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'finish_record'));
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: false });
});

/* the microphone: one, in the box; in Ask a spoken question answered aloud, in Draw a spoken picture */
const ASKED = 'What is the capital of France?';
async function talking(script = READY, pick = null) {
  const page = await open(script);
  await page.waitForSelector('.foot .state:text("Ready")');
  if (pick) await choose(page, pick.toLowerCase());
  await page.click('#voice');
  await page.waitForFunction(() => window.__ch.record);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  return page;
}
const heard = (page, text = ASKED) => page.evaluate(t => window.__ch.record.onmessage({ kind: 'Done', text: t }), text);
const voiceSays = (page, v) => page.evaluate(x => window.__ch.voice.onmessage(x), v);
// the voice is ready and its sound has started (the first Level is the first sound)
const speaks = async page => { await voiceSays(page, { kind: 'Speaking', own: false }); await voiceSays(page, { kind: 'Level', level: 0.3 }); };
const PARIS = { ...READY, pieces: [...words('Paris.'), { kind: 'Done' }] };
// a spoken question, answered, its answer being said
async function spoken(script = PARIS) {
  const page = await talking(script);
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  return page;
}

const thrown = page => calls(page, 'finish_record').then(c => c.filter(x => x[1]?.keep === false).length);
// put away every way it can be: a click outside, the hotkey or `wilco toggle`, the page hidden
async function putAway(page, how) {
  if (how === 'outside') return page.mouse.click(5, 700);
  if (how === 'hotkey') {
    await page.waitForFunction(() => window.__events?.['panel-hidden']);
    return page.evaluate(() => window.__events['panel-hidden']({}));
  }
  await page.evaluate(() => { Object.defineProperty(document, 'hidden', { value: true, configurable: true }); document.dispatchEvent(new Event('visibilitychange')); });
}

test('a call goes on with the panel closed: the next turn is heard and answered while hidden, and reopened it is where it was', async () => {
  for (const how of ['outside', 'hotkey', 'hidden']) {
    const page = await talking(PARIS);
    const before = await thrown(page);
    await putAway(page, how);
    assert.equal(await thrown(page), before, `${how}: the turn listening is kept`);
    await heard(page);
    await page.waitForSelector('.card[data-state="answered"]');
    await speaks(page);
    await voiceSays(page, { kind: 'Done' });
    await page.waitForFunction(() => document.querySelector('.card').dataset.talk === 'listening');
    await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
    await heard(page, 'And Italy?');
    await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
    assert.equal(await page.getAttribute('.card', 'data-call'), 'on', `${how}: still on the call`);
    assert.equal(await thrown(page), before, `${how}: nothing thrown away`);
    // the live call where it is: the tape with every line, not a fresh panel
    await page.waitForFunction(() => !document.querySelector('.tape .ln.you .w'));
    assert.deepEqual(await page.locator('.tape .ln.you p').allInnerTexts(), [ASKED, 'And Italy?']);
    assert.ok(await page.locator('.call').isVisible());
    await page.close();
  }
});

test('closing the panel while the microphone types turns it off, and nothing heard then lands', async () => {
  const page = await open(PARIS);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('#mic');
  await page.waitForFunction(() => window.__ch.record);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await page.mouse.click(5, 700);
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)?.[1], { keep: false });
  await heard(page, 'Room talk while hidden');
  await page.waitForTimeout(200);
  assert.equal(await page.inputValue('#q'), '');
  assert.equal((await calls(page, 'ask')).length, 0);
});

test('hidden while the answer is said, the call listens on once it is said', async () => {
  const page = await spoken();
  const before = await thrown(page);
  await page.evaluate(() => window.__events['panel-hidden']({}));
  assert.equal(await thrown(page), before, 'the turn under the voice stays');
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => document.querySelector('.card').dataset.talk === 'listening');
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
});

test('a spoken answer that fails says why and does not listen again', async () => {
  const page = await talking({ ...READY, pieces: [...words('Par'), { kind: 'Failed', text: 'The engine stopped.' }] });
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await voiceSays(page, { kind: 'Done' });
  await page.waitForTimeout(200);
  assert.equal((await calls(page, 'record')).length, 1);
  assert.match(await page.locator('.foot').innerText(), /The engine stopped\./);
});
const records = page => calls(page, 'record').then(c => c.length);

test('one way to talk out loud, in Ask and in Draw, and one Draw switch', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  assert.equal(await page.locator('#draw').count(), 1, 'one switch between the two');
  for (const gone of ['#keep', '#record', '#cancel', '#hint']) assert.equal(await page.locator(gone).count(), 0, `${gone} is gone`);
  assert.ok(await page.locator('.ask #voice').isVisible());
  assert.equal(await page.getAttribute('#voice', 'aria-label'), 'Talk out loud');
  await choose(page, 'draw');
  assert.ok(await page.locator('#voice').isVisible(), 'talking draws too');
});

test('pressing the microphone listens, shows the level, and what was said is asked aloud', async () => {
  const page = await talking(PARIS);
  assert.deepEqual((await calls(page, 'record'))[0][1].talk, true);
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  assert.equal(await page.getAttribute('#mic', 'aria-pressed'), 'true');
  assert.equal(await page.locator('.foot .state').innerText(), 'Listening');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Level', level: 0.7 }));
  assert.equal(await page.evaluate(() => document.querySelector('.card').style.getPropertyValue('--level')), '0.70');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/dropdown-talk-listening.png` });
  await heard(page);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  const [[, args]] = await calls(page, 'ask');
  assert.deepEqual(args.messages, [['user', ASKED]]);
  assert.equal(args.speak, true);
  assert.equal(await page.locator('.me').innerText(), ASKED);
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.answer').innerText(), 'Paris.');
});

test('the answer is said while it is written, and Hang up stops the words and the voice at once', async () => {
  const many = words(...Array.from({ length: 40 }, (_, i) => `w${i} `));
  const page = await talking({ ...READY, pieces: [...many, { kind: 'Done' }] });
  await heard(page);
  await page.waitForFunction(() => window.__ch.voice);
  await speaks(page);
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'speaking');
  assert.equal(await isLive(page), true);
  await voiceSays(page, { kind: 'Level', level: 0.8 });
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/dropdown-talk-speaking.png` });
  await page.click('#hangup');
  assert.equal((await calls(page, 'stop')).length, 1, 'one stop ends both: the app stops the voice with the words');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
  assert.ok(!(await page.locator('#stop').isVisible()));
  await voiceSays(page, { kind: 'Failed', text: 'Stopped.' });
  assert.equal(await page.locator('.foot .state').innerText(), 'Stopped');
  assert.equal(await isLive(page), false);
});

test('the voice going on after the words are written keeps Hang up, and stops on it', async () => {
  const page = await spoken({ ...READY, pieces: [...words('Paris is the capital.'), { kind: 'Done' }] });
  assert.equal(await page.locator('.foot .state').innerText(), 'Speaking');
  assert.ok(await page.locator('#hangup').isVisible());
  await page.click('#hangup');
  assert.ok((await calls(page, 'stop')).length >= 1);
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
});

test('pressing again, or Enter, ends the question; Hang up throws it away, Esc only closes the panel', async () => {
  let page = await talking();
  await page.keyboard.press('Control+Space');
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: true });
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'hearing');
  await page.close();
  page = await talking();
  await page.keyboard.press('Enter');
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: true });
  await page.close();
  page = await talking();
  const before = await thrown(page);
  await page.keyboard.press('Escape');
  assert.equal((await calls(page, 'hide_panel')).length, 1, 'Esc closes the panel');
  assert.equal(await thrown(page), before, 'and never hangs up');
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  await page.close();
  page = await talking();
  await page.click('#hangup');
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: false });
});

test('Ctrl+Space talks from the keyboard, in Ask and in Draw', async () => {
  for (const pick of ['Ask', 'Draw']) {
    const page = await open(READY);
    await page.waitForSelector('.foot .state:text("Ready")');
    await choose(page, pick.toLowerCase());
    await page.keyboard.press('Control+Space');
    await page.waitForFunction(() => window.__ch.record);
    assert.deepEqual((await calls(page, 'record'))[0][1].talk, true);
    assert.equal(await page.getAttribute('.card', 'data-mode'), pick.toLowerCase(), 'the choice stays');
    await page.close();
  }
});

test('nothing said says so, and asks nothing', async () => {
  const page = await talking();
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Nothing was heard.' }));
  await page.waitForSelector('.foot .state:text("Not heard")');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Nothing was heard.');
  assert.equal((await calls(page, 'ask')).length, 0);
});

test('a microphone that will not open says why', async () => {
  const page = await open({ ...READY, replies: { record: { error: 'Something is already being written down. Wait for it, or stop it.' } } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('#mic');
  await page.waitForSelector('.foot .state:text("Not heard")');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Something is already being written down. Wait for it, or stop it.');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
});

test('the talk shortcut while it speaks stops the voice and listens, never asking what was heard under it', async () => {
  const page = await spoken();
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  const before = (await calls(page, 'finish_record')).length;
  await page.keyboard.press('Control+Space');
  assert.equal((await calls(page, 'finish_record')).length, before, 'the room and the voice heard under it are not the question');
  assert.ok((await calls(page, 'stop_speaking')).length + (await calls(page, 'stop')).length >= 1, 'the voice was stopped');
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  assert.equal(await records(page), 2, 'the turn already listening under the voice');
  // the stopped voice ending later does not start a third turn or take the state back
  await voiceSays(page, { kind: 'Failed', text: 'Stopped.' });
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
});

/* hands-free: a spoken conversation goes on like a call until it goes quiet, or you type, stop or start anew */
test('a spoken conversation listens again by itself when the answer has been said', async () => {
  const page = await spoken();
  assert.equal(await records(page), 2, 'it listens under the voice, so the person can cut in');
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'speaking', 'out of sight while the answer is said');
  await voiceSays(page, { kind: 'Done' });
  assert.equal(await records(page), 2);
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Say the next question');
});

test('speaking over the answer cuts in: the voice is cut and the turn under it comes into view', async () => {
  const page = await spoken();
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'speaking');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'CutIn' }));
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  assert.equal(await page.locator('.foot .state').innerText(), 'Listening');
  // the voice ends stopped by the app, and the new turn goes on to be asked
  await voiceSays(page, { kind: 'Failed', text: 'Stopped.' });
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  await heard(page, 'And Italy?');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  assert.equal(await records(page), 2);
});

test('while it speaks and listens under the voice, the footer says you can talk over it', async () => {
  const page = await spoken();
  assert.equal(await page.locator('.foot .state').innerText(), 'Speaking');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  assert.equal(await page.locator('.foot .state').innerText(), 'Speaking');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Talk over it to cut in');
  // a voice it cannot hear past (no echo cancelling, no headphones) never says so
  await page.close();
  const quiet = await spoken();
  assert.notEqual(await quiet.locator('.foot .detail').innerText(), 'Talk over it to cut in');
});

test('when nothing is heard again, the microphone goes off and stays off', async () => {
  const page = await spoken();
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  // the app gives up after 8 s with nothing said (wilco-core talk::NOTHING)
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Nothing was heard.' }));
  assert.equal(await page.locator('.foot .state').innerText(), 'Ready');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Nothing heard, so the microphone is off');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
  await page.waitForTimeout(300);
  assert.equal(await records(page), 2);
  assert.equal((await calls(page, 'ask')).length, 1);
});

test('typing in a call never hangs up, and nothing lands in the hidden field, also while it listens', async () => {
  const page = await spoken();
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  const before = await thrown(page);
  // reopened, the page puts the keyboard in the field, out of sight in a call
  await page.evaluate(() => document.querySelector('#q').focus());
  await page.keyboard.type('And');
  assert.equal(await thrown(page), before);
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  assert.equal(await page.inputValue('#q'), '');
});

test('typed questions are answered in words only, even in a spoken conversation', async () => {
  const page = await spoken();
  await page.click('#hangup');
  await page.fill('#q', 'And typed now?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2 && document.querySelector('.card').dataset.state === 'answered');
  assert.equal((await calls(page, 'ask'))[1][1].speak, false);
});

test('Hang up while it speaks: it never listens again; Esc or typing then: the call goes on', async () => {
  for (const how of ['hangup', 'esc', 'type']) {
    const page = await spoken();
    const before = await thrown(page);
    if (how === 'hangup') await page.click('#hangup');
    if (how === 'esc') await page.keyboard.press('Escape');
    if (how === 'type') await page.keyboard.type('x');
    await voiceSays(page, { kind: 'Done' });
    await page.waitForTimeout(250);
    if (how === 'hangup') {
      assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: false }, 'the turn under the voice goes');
      assert.equal(await records(page), 2);
    } else {
      assert.equal(await thrown(page), before, `${how}: nothing thrown away`);
      assert.equal(await page.getAttribute('.card', 'data-call'), 'on', how);
      assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening', how);
    }
    await page.close();
  }
});

test('Hang up while it listens turns the microphone off, and nothing said then is asked', async () => {
  const page = await spoken();
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await page.click('#hangup');
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: false });
  await heard(page, 'Something said after hanging up');
  await page.waitForTimeout(200);
  assert.equal((await calls(page, 'ask')).length, 1, 'only the first question');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
});

test('it never listens again while a picture is being drawn', async () => {
  const page = await spoken();
  await page.click('#hangup');
  await choose(page, 'draw');
  await page.fill('#q', 'a lighthouse');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.draw);
  await voiceSays(page, { kind: 'Done' });
  await page.waitForTimeout(200);
  assert.equal(await records(page), 2, 'no listening during the drawing');
  assert.equal(await page.getAttribute('.card', 'data-state'), 'drawing');
});

/* Read aloud: any answer, when asked for */
async function answered(text = 'Paris is **the** capital.') {
  const page = await open({ ...READY, pieces: [...words(text), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'Capital of France?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  return page;
}
const aloudBtn = page => page.locator('.turn:not(.was) .aloud');

test('an answer is read aloud only when asked, and pressing again stops it', async () => {
  const page = await answered();
  assert.equal((await calls(page, 'ask'))[0][1].speak, false, 'a typed question is answered in words');
  assert.ok(await aloudBtn(page).isVisible());
  assert.equal(await aloudBtn(page).innerText(), 'Read aloud');
  await aloudBtn(page).click();
  assert.deepEqual((await calls(page, 'say'))[0][1].text, 'Paris is **the** capital.');
  assert.equal((await calls(page, 'say'))[0][1].answer, true);
  assert.equal(await aloudBtn(page).innerText(), 'Stop reading');
  assert.equal(await aloudBtn(page).getAttribute('aria-pressed'), 'true');
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'speaking');
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Speaking' }));
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Level', level: 0.7 }));
  assert.equal(await page.locator('.foot .state').innerText(), 'Reading aloud');
  assert.equal(await isLive(page), true);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/dropdown-read-aloud.png` });
  await aloudBtn(page).click();
  assert.equal((await calls(page, 'stop_speaking')).length, 1);
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  assert.equal(await aloudBtn(page).innerText(), 'Read aloud');
  assert.equal(await page.locator('.foot .state').innerText(), 'Stopped');
  assert.equal(await isLive(page), false);
  assert.equal(await records(page), 0, 'reading aloud never listens after');
});

test('an answer still being read moves up with its own Stop reading; the new answer reads itself', async () => {
  const page = await answered();
  await aloudBtn(page).click();
  await page.fill('#q', 'And Italy?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => document.querySelectorAll('.turn.was').length === 1 && document.querySelector('.card').dataset.state === 'answered');
  const old = page.locator('.turn.was .aloud');
  assert.equal(await old.innerText(), 'Stop reading');
  assert.equal(await aloudBtn(page).innerText(), 'Read aloud');
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Done' }));
  assert.equal(await old.innerText(), 'Read aloud');
  await aloudBtn(page).click();
  assert.equal((await calls(page, 'say')).length, 2, 'the new answer is read, not the old one stopped');
});

test('Hang up before the microphone is open throws the turn away, and a late start is ignored', async () => {
  const page = await open(PARIS);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('#voice');
  await page.waitForFunction(() => window.__ch.record);
  await page.click('#hangup');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await page.waitForTimeout(300);
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
  assert.notEqual(await page.locator('.foot .state').innerText(), 'Listening');
  await heard(page);
  await page.waitForTimeout(200);
  assert.equal((await calls(page, 'ask')).length, 0);
});

test('reading aloud ends by itself; Stop and the microphone cut it', async () => {
  const page = await answered();
  await aloudBtn(page).click();
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Done' }));
  assert.equal(await page.locator('.foot .state').innerText(), 'Read aloud');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
  await aloudBtn(page).click();
  await page.click('#stop');
  assert.equal((await calls(page, 'stop_speaking')).length, 1);
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await aloudBtn(page).click();
  await page.click('#mic');
  assert.equal((await calls(page, 'stop_speaking')).length, 2);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'record'));
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  // outside a call the microphone only dictates: what is said is typed, never asked
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Done', text: 'and Spain' }));
  await page.waitForFunction(() => document.querySelector('#q').value === 'and Spain');
  await page.waitForTimeout(200);
  assert.equal((await calls(page, 'ask')).length, 1, 'only the first, typed question');
  assert.equal(await page.getAttribute('.card', 'data-call'), null);
});

test('a voice that cannot be made says why', async () => {
  const page = await answered();
  await aloudBtn(page).click();
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Failed', text: 'Could not play the sound.' }));
  assert.equal(await page.locator('.foot .state').innerText(), 'Not said');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Could not play the sound.');
});

/* scroll back: the whole conversation on the card, newest at the bottom */
async function conversation(n, text = 'Short answer.') {
  const page = await open({ ...READY, pieces: [...words(text), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  for (let i = 1; i <= n; i++) {
    await page.fill('#q', `Question ${i}`);
    await page.press('#q', 'Enter');
    await page.waitForFunction(k => window.__calls.filter(c => c[0] === 'ask').length === k && document.querySelector('.card').dataset.state === 'answered', i);
  }
  return page;
}
const atBottom = page => page.evaluate(() => { const s = document.querySelector('.sheet'); return s.scrollHeight - s.scrollTop - s.clientHeight < 4; });

test('earlier questions and answers stay above the newest, and each can be read aloud', async () => {
  const page = await conversation(3);
  assert.deepEqual(await page.locator('.past .q').allInnerTexts(), ['Question 1', 'Question 2']);
  assert.deepEqual(await page.locator('.past .a').allInnerTexts(), ['Short answer.', 'Short answer.']);
  assert.equal(await page.locator('.me').innerText(), 'Question 3');
  await page.locator('.past .aloud').first().click();
  assert.equal((await calls(page, 'say'))[0][1].text, 'Short answer.');
});

test('a long conversation scrolls in the card and follows the newest words', async () => {
  const page = await conversation(4, 'Line. '.repeat(60));
  const box = await page.locator('.card').boundingBox();
  assert.ok(box.y + box.height <= 800, 'the card stays on the screen');
  assert.ok(await page.evaluate(() => { const s = document.querySelector('.sheet'); return s.scrollHeight > s.clientHeight; }));
  assert.ok(await atBottom(page));
  assert.ok(!(await page.locator('#newest').isVisible()));
  await page.screenshot({ path: `${SHOTS}/dropdown-conversation.png` });
});

test('scrolled up to read, new words never pull you down; Newest goes back', async () => {
  const long = words(...Array.from({ length: 30 }, () => 'Line of words. '));
  const page = await open({ ...READY, pieces: [...long, { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'First');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  await page.fill('#q', 'Second');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => document.querySelector('.answer').textContent.length > 30);
  await page.locator('.sheet').hover();
  await page.mouse.wheel(0, -2000);
  await page.waitForFunction(() => document.querySelector('.sheet').scrollTop === 0);
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.evaluate(() => document.querySelector('.sheet').scrollTop), 0, 'left where the reader is');
  assert.ok(await page.locator('#newest').isVisible());
  await page.click('#newest');
  assert.ok(await atBottom(page));
  assert.ok(!(await page.locator('#newest').isVisible()));
});

test('a picture stays in the conversation above the next question, and New clears it all', async () => {
  const page = await open({ ...READY, pieces: [...words('A lighthouse.'), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await choose(page, 'draw');
  await page.fill('#q', 'a lighthouse');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.draw);
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Done', path: '/p/a.png', image: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==' }));
  await page.waitForSelector('.card[data-state="drawn"]');
  await choose(page, 'ask');
  await page.fill('#q', 'what is in it?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.past .picture img').count(), 1);
  assert.equal(await page.locator('.past .q').innerText(), 'a lighthouse');
  assert.equal(await page.locator('.past canvas, .past [id]').count(), 0, 'no copies of the live parts');
  await page.click('#fresh');
  assert.equal(await page.locator('.past *').count(), 0);
  assert.equal(await page.locator('.me').innerText(), '');
});

/* the live strands: they move only while the machine listens, speaks, or thinks */
const strands = page => page.evaluate(() => document.querySelector('#live').toDataURL());
const frames = page => page.evaluate(() => window.__raf);
async function moving(page) {
  const a = await strands(page);
  return page.waitForFunction(a => document.querySelector('#live').toDataURL() !== a, a, { timeout: 3000 }).then(() => true, () => false);
}
// an answer's trace finishes drawing first: wait until two looks 300 ms apart agree
async function settle(page) {
  let n = await frames(page);
  for (let i = 0; i < 20; i++) {
    await page.waitForTimeout(300);
    const m = await frames(page);
    if (m === n) return;
    n = m;
  }
}
async function stillAtRest(page) {
  await settle(page);
  const n = await frames(page);
  await page.waitForTimeout(500);
  return (await frames(page)) === n;
}

test('the live strands move while it listens and speaks, and stop entirely at rest', async () => {
  const page = await talking(PARIS);
  assert.equal(await page.getAttribute('.card', 'data-live'), 'listen');
  assert.ok(await page.locator('#live').isVisible());
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Level', level: 0.8 }));
  assert.ok(await moving(page), 'listening moves');
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  assert.equal(await page.getAttribute('.card', 'data-live'), 'speak');
  assert.ok(await moving(page), 'speaking moves');
  await page.click('#hangup');
  assert.equal(await page.getAttribute('.card', 'data-live'), null);
  assert.ok(!(await page.locator('#live').isVisible()));
  assert.ok(await stillAtRest(page), 'no frames at rest');
});

test('thinking and writing draw no strand: the trail says it', async () => {
  const page = await open({ ...READY, pieces: [] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'Hard one');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.ask);
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Thinking', text: 'hmm' }));
  await page.waitForSelector('.st[data-kind="think"].now');
  assert.equal(await page.getAttribute('.card', 'data-live'), null);
  assert.ok(!(await page.locator('#live').isVisible()), 'no grey line');
  await settle(page);
  const n = await frames(page);
  await page.waitForTimeout(500);
  assert.equal(await frames(page), n, 'no frames while it thinks');
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Words', text: 'w' }));
  await page.waitForSelector('.st[data-kind="write"].now');
  assert.equal(await page.getAttribute('.card', 'data-live'), null);
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Done' }));
  await page.waitForSelector('.card[data-state="answered"]');
  assert.ok(await stillAtRest(page));
});

test('with reduced motion the strands hold still', async () => {
  const page = await talking({ ...PARIS, reduce: true });
  assert.equal(await page.getAttribute('.card', 'data-live'), 'listen');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Level', level: 0.8 }));
  assert.ok(!(await moving(page)), 'held still');
  const n = await frames(page);
  await page.waitForTimeout(300);
  assert.equal(await frames(page), n);
});


test('All sheets opens the full app, quietly, when nothing is being made', async () => {
  const many = words(...Array.from({ length: 30 }, (_, i) => `w${i} `));
  const page = await open({ ...READY, pieces: [...many, { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  assert.ok(await page.locator('button#sheets').isVisible());
  await page.fill('#q', 'Long one');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="asking"]');
  assert.ok(!(await page.locator('button#sheets').isVisible()), 'not while the answer is written');
  await page.waitForSelector('.card[data-state="answered"]');
  await page.click('button#sheets');
  assert.equal((await calls(page, 'open_sheets')).length, 1);
});

/* first run: no model to talk to yet */
const APACHE = 'Apache 2.0: free for any use, at home or at work.';
const FIRST = {
  can: 'This computer can talk, read pictures, listen, speak and draw, on its NVIDIA RTX A1000 Laptop GPU (4 GB).',
  found: [{ path: '/home/x/Downloads', label: '~/Downloads', models: ['gemma-4-E2B-it-Q4_0', 'Qwen3-4B-Q4_K_M'] }],
  starter: {
    size: 36.6 * GB, left: 36.6 * GB,
    models: [
      { name: 'MiniCPM 5', does: 'Answers, writes and explains. The everyday model.', licence: APACHE, size: 8.5 * GB },
      { name: 'LFM3 1.7B', does: 'Short answers, at once.', licence: 'LFM Open License: free, unless your company earns 10 million dollars a year or more.', size: 1.7 * GB },
      { name: 'Kokoro', does: 'Reads text aloud.', licence: APACHE, size: 0.25 * GB },
    ],
  },
  talk: { size: 1.7 * GB, left: 1.7 * GB, models: [{ name: 'LFM3 1.7B', does: 'Short answers, at once.', licence: 'LFM Open License: free, unless your company earns 10 million dollars a year or more.', size: 1.7 * GB }] },
};
const NO_MODELS = { status: [{ kind: 'Failed', text: 'No models found in /home/x/models.' }], pieces: [], replies: { first_run: FIRST } };

async function openFirst(script = NO_MODELS) {
  const page = await open(script);
  await page.waitForSelector('.card[data-view="first"]');
  return page;
}

test('with no model to talk to, the card is the first-run sheet: what it can do, sizes, time, licences', async () => {
  const page = await openFirst();
  assert.equal(await page.locator('.first .can').innerText(), FIRST.can);
  assert.ok(!(await page.locator('#q').isVisible()));
  assert.equal(await page.locator('#starter .label').innerText(), 'Get the starter pack');
  assert.match(await page.locator('#starter .cost').innerText(), /^36\.6 GB, about \d+ minutes$/);
  assert.equal(await page.locator('#talk-only .label').innerText(), 'Just talk for now');
  assert.match(await page.locator('#talk-only .cost').innerText(), /^1\.7 GB, about \d+ minutes?$/);
  const lic = await page.locator('.first .licences li').allInnerTexts();
  assert.deepEqual(lic, [
    `MiniCPM 5, Kokoro: ${APACHE}`,
    'LFM3 1.7B: LFM Open License: free, unless your company earns 10 million dollars a year or more.',
  ]);
  assert.equal(await page.locator('.foot .state').innerText(), 'No models yet');
  assert.ok(await page.evaluate(() => document.activeElement.id === 'starter'));
  await page.screenshot({ path: `${SHOTS}/dropdown-first-run.png` });
});

test('models found elsewhere are offered with no download', async () => {
  const page = await openFirst();
  const found = page.locator('.first .found li');
  assert.equal(await found.locator('.name').innerText(), '~/Downloads');
  assert.equal(await found.locator('.meta').innerText(), 'Ready to use, no download: gemma-4-E2B-it-Q4_0, Qwen3-4B-Q4_K_M');
  await found.locator('button[aria-label="Use these"]').click();
  assert.deepEqual((await calls(page, 'use_folder'))[0][1], { path: '/home/x/Downloads' });
});

test('get the starter pack: progress in the card, then the box once the models are in', async () => {
  const page = await openFirst();
  await page.click('#starter');
  assert.equal((await calls(page, 'get_pack'))[0][1].which, 'starter');
  await page.evaluate(() => window.__ch.get_pack.onmessage({ kind: 'Progress', done: 12 * 2 ** 30, total: 36.6 * 2 ** 30 }));
  assert.match(await page.locator('.first .doing').innerText(), /^12\.0 of 36\.6 GB/);
  assert.equal(await page.locator('.first .bar').evaluate(b => b.style.getPropertyValue('--done')), String(12 / 36.6));
  assert.ok(await page.locator('.first button[aria-label="Stop"]').isVisible());
  assert.ok(!(await page.locator('#starter').isVisible()));
  assert.equal(await isLive(page), true);
  assert.match(await page.locator('.foot .detail').innerText(), /^The starter pack, 12\.0 of 36\.6 GB/);
  assert.ok(!(await page.locator('.first .found').isVisible()));
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${SHOTS}/dropdown-first-run-getting.png` });
  await page.evaluate(() => { window.__status = { kind: 'Starting', text: 'Adding the new model' }; window.__ch.get_pack.onmessage({ kind: 'Done' }); });
  assert.equal(await page.locator('.first .doing').innerText(), 'Downloaded and checked. Starting the models…');
  await page.evaluate(() => { window.__replies = { first_run: null }; window.__status = { kind: 'Ready' }; });
  await page.waitForSelector('.card[data-view="ask"] .foot .state:text("Ready")');
  assert.ok(await page.locator('#q').isVisible());
});

test('the models downloaded but not starting says why, and the buttons come back', async () => {
  const page = await openFirst();
  await page.click('#starter');
  await page.evaluate(() => { window.__status = { kind: 'Starting', text: 'Adding the new model' }; window.__ch.get_pack.onmessage({ kind: 'Done' }); });
  await page.evaluate(() => { window.__status = { kind: 'Failed', text: 'The graphics card is too full.' }; });
  await page.waitForSelector('.first .doing:text("Could not start the models: The graphics card is too full.")');
  assert.equal(await page.locator('.foot .state').innerText(), 'Could not start');
  assert.equal(await isLive(page), false);
  assert.ok(await page.locator('#starter').isVisible());
});

test('Stop ends the download, and the next try carries on', async () => {
  const page = await openFirst();
  await page.click('#talk-only');
  assert.equal((await calls(page, 'get_pack'))[0][1].which, 'talk');
  await page.evaluate(() => window.__ch.get_pack.onmessage({ kind: 'Progress', done: 0.5 * 2 ** 30, total: 1.7 * 2 ** 30 }));
  await page.click('.first button[aria-label="Stop"]');
  assert.equal((await calls(page, 'stop_download')).length, 1);
  await page.evaluate(f => { window.__replies = { first_run: { ...f, talk: { ...f.talk, left: 1.2 * 2 ** 30 } } }; }, FIRST);
  await page.evaluate(() => window.__ch.get_pack.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.waitForSelector('#talk-only .cost:text("1.2 GB left")');
  assert.equal(await page.locator('.first .doing').innerText(), 'Stopped. It carries on from where it stopped.');
  assert.ok(await page.locator('#starter').isVisible());
});

test('a failed download says why', async () => {
  const page = await openFirst();
  await page.click('#starter');
  await page.evaluate(() => window.__ch.get_pack.onmessage({ kind: 'Failed', text: 'The download of x.gguf was damaged. Try again.' }));
  await page.waitForSelector('.first .doing:text("The download of x.gguf was damaged. Try again.")');
});

test('first run by keyboard: the starter pack has focus, Tab reaches just talk, Enter starts it, Esc closes', async () => {
  const page = await openFirst();
  await page.keyboard.press('Tab');
  assert.ok(await page.evaluate(() => document.activeElement.id === 'talk-only'));
  await page.keyboard.press('Enter');
  assert.equal((await calls(page, 'get_pack'))[0][1].which, 'talk');
  await page.keyboard.press('Escape');
  assert.equal((await calls(page, 'hide_panel')).length, 1);
});

/* states: the app's live picture of what the machine is doing */
const LINE = (state, detail, level = 'work') => ({ state, detail, level, text: `${state} ${detail}` });
const footText = async page => `${await page.locator('.foot .state').innerText()} ${await page.locator('.foot .detail').innerText()}`.trim();

test('the footer says what the machine is doing: loading, unloading, downloading, the voice starting', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  for (const [line, want] of [
    [LINE('Loading', 'minicpm5 · 42%'), 'Loading minicpm5 · 42%'],
    [LINE('Unloading', 'qwen3.6'), 'Unloading qwen3.6'],
    [LINE('Voice starting', ''), 'Voice starting'],
    [LINE('Downloading', 'drawing engine 310/650 MB · 2 min'), 'Downloading drawing engine 310/650 MB · 2 min'],
    [LINE('Could not load', 'bad', 'fail'), 'Could not load bad'],
  ]) {
    await push(page, { line });
    await page.waitForFunction(w => `${document.querySelector('.foot .state').textContent} ${document.querySelector('.foot .detail').textContent}`.trim() === w, want);
  }
  assert.equal(await isLive(page), false, 'a failure is not work');
  await push(page, { line: LINE('Loading', 'minicpm5 · 42%') });
  await page.waitForSelector('.card.live');
  await page.screenshot({ path: `${SHOTS}/dropdown-state-loading.png` });
  // back at rest: Ready, with what is in memory
  await push(page, { line: { state: 'Ready', detail: 'minicpm5 in memory', level: 'rest', text: 'Ready, minicpm5 in memory' } });
  await page.waitForFunction(() => document.querySelector('.foot .detail').textContent === 'minicpm5 in memory');
  assert.equal(await footText(page), 'Ready minicpm5 in memory');
  await page.waitForSelector('.card:not(.live)');
});

test('a model loading while an answer is asked for says Loading, then the words come', async () => {
  const page = await open({ ...READY, pieces: [] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await page.fill('#q', 'Hello?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Thinking")');
  await push(page, { line: LINE('Loading', 'minicpm5 · 7%') });
  await page.waitForFunction(() => document.querySelector('.foot .detail').textContent === 'minicpm5 · 7%');
  await page.screenshot({ path: `${SHOTS}/dropdown-state-asking-loading.png` });
  await push(page, { line: { state: 'Ready', detail: 'minicpm5 in memory', level: 'rest', text: '' } });
  await page.waitForSelector('.foot .state:text("Thinking")');
  await page.evaluate(() => window.__calls.find(c => c[0] === 'ask'));
});

test('the page knows its own listening, speaking and drawing better: those lines do not cover it', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await page.fill('#q', 'Hi');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Thinking")');
  await push(page, { line: LINE('Speaking', '') });
  await page.waitForTimeout(300);
  assert.equal(await page.locator('.foot .state').innerText(), 'Thinking');
});

test('nothing is polled at rest: the page asks the app nothing while nothing changes', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await page.waitForTimeout(500);
  const before = await page.evaluate(() => window.__calls.map(c => c[0]));
  await page.waitForTimeout(4000);
  const after = await page.evaluate(() => window.__calls.map(c => c[0]));
  assert.deepEqual(after.slice(before.length), [], 'no calls at rest');
  assert.equal(after.filter(c => c === 'status').length, 1, 'the engine state is looked at once, then pushed');
});

test('a failure the machine reports waits for the page to be at rest: never over the first-run sheet or a new question', async () => {
  const page = await open({ ...NO_MODELS });
  await page.waitForSelector('.card[data-view="first"]');
  await page.waitForFunction(() => window.__ch.now);
  const fail = { state: 'Could not start', detail: 'No models found', level: 'fail', text: 'Could not start: No models found' };
  await push(page, { engine: { kind: 'Failed', text: 'No models found in /home/x/models.' }, line: fail });
  await page.waitForTimeout(300);
  assert.equal(await page.locator('.foot .state').innerText(), 'No models yet');

  const asking = await open({ ...READY, pieces: [] });
  await asking.waitForSelector('.foot .state:text("Ready")');
  await asking.waitForFunction(() => window.__ch.now);
  await push(asking, { line: LINE('Could not load', 'bad', 'fail') });
  await asking.waitForSelector('.foot .state:text("Could not load")');
  await asking.fill('#q', 'Another question, another model');
  await asking.press('#q', 'Enter');
  await asking.waitForTimeout(300);
  assert.equal(await asking.locator('.foot .state').innerText(), 'Thinking');
});

test('while an answer is written, the engine changing waits in one retry, not one per change', async () => {
  const page = await open({ ...READY, pieces: [] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await page.fill('#q', 'Hello?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Thinking")');
  await page.evaluate(() => {
    window.__retries = 0;
    const st = window.setTimeout;
    window.setTimeout = (f, ms, ...a) => { if (ms === 2000) window.__retries++; return st(f, ms, ...a); };
  });
  for (const t of ['a', 'b', 'c', 'd']) await push(page, { engine: { kind: 'Starting', text: t } });
  assert.equal(await page.evaluate(() => window.__retries), 1);
});

/* one conversation across Ask, Draw and the voice */
const DONE_PIC = (page, path = '/p/fox.png') => page.evaluate(([p, x]) => window.__ch.draw.onmessage({ kind: 'Done', path: x, image: p }), [ONE_PX, path]);
const ONE_PX = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
const asks = page => calls(page, 'ask');

test('the owner\'s timeline: a picture typed, a call while it draws, asked about it once it is done by the talk model, and the next turn goes on in the same conversation', async () => {
  const page = await open({ ...READY, pieces: [...words('A brown fox in a field.'), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await choose(page, 'draw');
  await page.fill('#q', 'a fox');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.draw);
  await page.keyboard.press('Control+Space');
  await page.waitForFunction(() => window.__ch.record);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Step', done: 3, total: 8 }));
  assert.ok(!(await page.locator('.sheet').isVisible()), 'the picture drawing is out of sight in the call');
  await heard(page, 'What do you think about this first picture?');
  await page.waitForTimeout(150);
  assert.equal((await asks(page)).length, 0, 'not dropped, not asked over the drawing: it waits');
  assert.equal(await page.locator('.turn .later').innerText(), 'What do you think about this first picture?');
  assert.equal(await records(page), 1, 'one question waiting: it stops listening until it is answered');
  await DONE_PIC(page);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  const [[, a]] = await asks(page);
  assert.equal(a.picture, false, 'said in a call: the talk model answers');
  assert.equal(a.speak, true);
  assert.deepEqual(a.messages, [['user', 'a fox'], ['assistant', a.messages[1][1]], ['user', 'What do you think about this first picture?']]);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length >= 2);
  await heard(page, 'Yeah.');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  const second = (await asks(page))[1][1];
  assert.equal(second.messages.length, 5, 'the same conversation, with its context');
  assert.equal(await page.getAttribute('.card', 'data-mode'), 'draw', 'the Draw choice is left as it was');
});

test('a typed question while a picture is drawn is answered once it is done', async () => {
  const page = await drawing('a lighthouse');
  await choose(page, 'ask');
  await page.fill('#q', 'Why are lighthouses striped?');
  await page.press('#q', 'Enter');
  await page.waitForTimeout(150);
  assert.equal((await asks(page)).length, 0);
  assert.equal(await page.inputValue('#q'), '', 'taken, not ignored');
  assert.equal(await page.locator('.foot .detail').innerText(), "I'll answer when the picture is done");
  await DONE_PIC(page);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  const [[, a]] = await asks(page);
  assert.equal(a.speak, false);
  assert.equal(a.messages.at(-1)[1], 'Why are lighthouses striped?');
  assert.equal(a.messages.length, 3, 'the picture is part of the conversation');
});

test('a question after a failed picture is still answered, and the failure is on the card', async () => {
  const page = await drawing('a lighthouse');
  await choose(page, 'ask');
  await page.fill('#q', 'Still there?');
  await page.press('#q', 'Enter');
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Failed', text: 'The graphics card is too full to draw right now.' }));
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.match(await page.locator('.past .turn').last().innerText(), /The graphics card is too full/);
});

test('a question that fails says why on the card and the footer', async () => {
  const no = 'Not ready yet.';
  const page = await drawing('a fox');
  await DONE_PIC(page);
  await page.waitForSelector('.card[data-state="drawn"]');
  await page.evaluate(n => { window.__replies = { ask: { error: n } }; }, no);
  await choose(page, 'ask');
  await page.fill('#q', 'Describe it');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal((await asks(page))[0][1].picture, true);
  assert.match(await page.locator('.turn:not(.was) .trail .st.fail .t').innerText(), new RegExp(no));
  assert.equal(await page.locator('.foot .detail').innerText(), no);
});

test('New while a picture is drawn stops the drawing, so it never joins the new conversation', async () => {
  const page = await drawing('a fox');
  // New is hidden while it draws; the handler still must not leave a drawing running
  await page.evaluate(() => document.querySelector('#fresh').click());
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'stop_draw'));
});

test('a question waiting for the picture is dropped when the panel is put away', async () => {
  const page = await drawing('a lighthouse');
  await choose(page, 'ask');
  await page.fill('#q', 'Why are lighthouses striped?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__events?.['panel-hidden']);
  await page.evaluate(() => window.__events['panel-hidden']({}));
  assert.ok(await page.locator('.turn .later').isHidden());
  await DONE_PIC(page);
  await page.waitForTimeout(200);
  assert.equal((await asks(page)).length, 0, 'not asked, nor said, with the panel hidden');
});

test('the guess: "draw me…" typed in Ask lights Draw, Enter draws; Alt+Enter and Tab flip it', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  const lit = () => page.getAttribute('#draw', 'aria-pressed');
  await page.fill('#q', 'Draw me a picture of a fox');
  assert.equal(await lit(), 'true');
  await page.press('#q', 'Alt+Enter');
  assert.equal(await lit(), 'false');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q', 'Alt+Enter stays in the box');
  assert.equal(await calls(page, 'draw').then(c => c.length), 0, 'Alt+Enter only flips');
  await page.press('#q', 'Tab');
  assert.equal(await lit(), 'true');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q', 'Tab with words flips, and stays in the box');
  await page.click('#draw');
  assert.equal(await lit(), 'false');
  await page.click('#draw');
  assert.equal(await lit(), 'true');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.draw);
  assert.equal((await calls(page, 'draw'))[0][1].prompt, 'a fox');
  assert.equal(await page.inputValue('#q'), '');
  await page.focus('#q');
  await page.press('#q', 'Tab');
  assert.notEqual(await page.evaluate(() => document.activeElement.id), 'q', 'an empty box: Tab moves on, as everywhere');
  await page.close();
  const p2 = await open({ ...READY, pieces: [...words('Hm.'), { kind: 'Done' }] });
  await p2.waitForSelector('.foot .state:text("Ready")');
  await p2.fill('#q', 'paint a sunset over the sea');
  await p2.press('#q', 'Alt+Enter');
  await p2.press('#q', 'Enter');
  await p2.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.equal((await calls(p2, 'draw')).length, 0, 'flipped to Ask: asked');
  // in Draw, a question is guessed as Ask
  await choose(p2, 'draw');
  await p2.fill('#q', 'what is in it?');
  assert.equal(await p2.getAttribute('#draw', 'aria-pressed'), 'false');
});

test('Send says what Enter does, with the model that will do it, and Tab flips it', async () => {
  // drawing is not a role: the drawing model comes from models()
  const models = [...SHELF.models, { id: 'flux3-image-klein', size: GB, roles: ['draw'], state: { kind: 'Unloaded' }, inputs: [], context: 0 }];
  const page = await open({ ...READY, pieces: [...words('Hm.'), { kind: 'Done' }], replies: { roles: ROLES, models } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => document.querySelector('#pick').textContent === 'MiniCPM5');
  const says = () => page.getAttribute('#send', 'aria-label');
  await page.fill('#q', 'draw a lighthouse at dusk');
  await page.waitForFunction(() => document.querySelector('#send').getAttribute('aria-label') === 'Draw it with FLUX');
  assert.equal(await page.locator('#send .tip').innerText(), 'Draw it with FLUXEnter');
  await page.fill('#q', 'why is the sky orange');
  assert.equal(await says(), 'Ask MiniCPM5');
  await page.press('#q', 'Tab');
  assert.equal(await says(), 'Draw it with FLUX');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'draw'));
  assert.equal((await calls(page, 'draw'))[0][1].prompt, 'why is the sky orange');
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Failed', text: 'No.' }));
  await page.fill('#q', 'draw a lighthouse at dusk');
  await page.press('#q', 'Tab');
  assert.equal(await says(), 'Ask MiniCPM5');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.equal((await calls(page, 'ask'))[0][1].messages.at(-1)[1], 'draw a lighthouse at dusk');
  // Shift+Enter is a new line, never a send
  await page.waitForSelector('.card[data-state="answered"]');
  await page.fill('#q', 'one');
  await page.press('#q', 'Shift+Enter');
  await page.type('#q', 'two');
  assert.equal(await page.inputValue('#q'), 'one\ntwo');
  assert.equal((await calls(page, 'ask')).length, 1);
});

test('with no drawing engine known, Send says only what Enter does', async () => {
  const page = await open({ ...READY, replies: { roles: ROLES, models: SHELF.models } });
  await page.waitForFunction(() => document.querySelector('#pick').textContent === 'MiniCPM5');
  await page.fill('#q', 'draw a lighthouse at dusk');
  const says = () => page.getAttribute('#send', 'aria-label');
  assert.equal(await says(), 'Draw it');
  // the drawing engine running now is a label, never a model name: it stays out of Send's label
  await push(page, { running: [{ kind: 'draw', id: 'draw', name: 'The drawing engine', state: 'Drawing', progress: null, text: '', gpu: 0, ram: 0, act: null }] });
  await page.waitForTimeout(300);
  assert.equal(await says(), 'Draw it');
});

test('reduced motion holds the wing still', async () => {
  const many = words(...Array.from({ length: 40 }, (_, i) => `w${i} `));
  for (const reduce of [false, true]) {
    const page = await open({ ...READY, reduce, pieces: [...many, { kind: 'Done' }] });
    await page.waitForSelector('.foot .state:text("Ready")');
    await page.fill('#q', 'Long one');
    await page.press('#q', 'Enter');
    await page.waitForSelector('.card.live');
    const anim = await page.evaluate(() => [getComputedStyle(document.querySelector('#wing')).animationName, document.querySelector('#wing').classList.contains('go')]);
    if (reduce) assert.deepEqual(anim, ['none', false]);
    else assert.notEqual(anim[0], 'none', 'it flies while it works');
    await page.close();
  }
});

test('failure drops the wing, and the status word is red', async () => {
  const page = await open({ status: [{ kind: 'Failed', text: 'The engine stopped.' }], pieces: [] });
  await page.waitForSelector('.foot .state:text("Could not start")');
  assert.equal(await page.getAttribute('.card', 'data-fail'), 'yes');
  assert.ok(await page.locator('.foot .state.fail').isVisible());
  assert.equal(await page.locator('.foot .state').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  // the wing turns red over a short fade
  await page.waitForFunction(() => getComputedStyle(document.querySelector('#wing')).fill === 'rgb(224, 72, 61)');
  await page.screenshot({ path: `${SHOTS}/dropdown-failed.png` });
  await page.evaluate(() => { window.__status = { kind: 'Ready' }; });
  await page.waitForSelector('.foot .state:text("Ready")');
  assert.equal(await page.getAttribute('.card', 'data-fail'), null);
  assert.equal(await page.locator('.foot .state.fail').count(), 0);
});

test('the guess by voice: read this aloud reads, the rest is asked, a picture asked for too', async () => {
  const page = await spoken();
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await heard(page, 'Read this aloud.');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'say'));
  assert.deepEqual((await calls(page, 'say'))[0][1].text, 'Paris.', 'the last answer, read');
  assert.equal((await asks(page)).length, 1);
  await page.close();
  const p2 = await talking(PARIS);
  await heard(p2, 'Can you paint me a picture of a red barn?');
  await p2.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.equal((await calls(p2, 'draw')).length, 0, 'said in a call, it is asked, not drawn');
});

test('noise taken for words is not asked: Didn\'t catch that, and it listens again once', async () => {
  const page = await spoken();
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: "Didn't catch that." }));
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 3);
  assert.equal(await page.locator('.foot .detail').innerText(), "Didn't catch that. Say it again");
  // right after the answer, words the speech model was not sure were speech are not asked either
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Done', text: "He'd actually had the contacts I had with me on.", sure: 0.55 }));
  await page.waitForTimeout(200);
  assert.equal((await asks(page)).length, 1, 'only the first question');
  assert.equal(await page.locator('.foot .state').innerText(), "Didn't catch that");
  assert.equal(await records(page), 3, 'twice not caught: the microphone goes off');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
});

test('a question pressed for is asked even when the speech model was unsure', async () => {
  const page = await talking(PARIS);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Done', text: 'What is the capital of France?', sure: 0.55 }));
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
});

test('each answer signs off with its model, time and over, and keeps it when it moves up', async () => {
  const page = await open({ ...READY, model: 'lfm3-1.7b', pieces: [...words('Hi.'), { kind: 'Done' }] });
  for (const q of ['one', 'two']) {
    await page.fill('#q', q);
    await page.press('#q', 'Enter');
    await page.waitForFunction(n => window.__calls.filter(c => c[0] === 'ask').length === n && document.querySelector('.card').dataset.state === 'answered', q === 'one' ? 1 : 2);
  }
  assert.match(await page.locator('.turn:not(.was) .log').innerText(), /^LFM3, (<1|\d+) s, over$/);
  assert.match(await page.locator('.past .log').innerText(), /^LFM3, (<1|\d+) s, over$/);
  assert.equal(await page.locator('#again').count(), 1, 'one Again, on the newest turn');
  assert.equal(await page.locator('.turn:not(.was) .who .face').getAttribute('src').then(u => /face-lfm3\.webp$/.test(u)), true, 'the crew face of the model that answered');
});

// the start: scene, Standing by, three jobs, today's sessions
const todayAt = (h, m) => Math.floor(new Date(new Date().setHours(h, m, 0, 0)) / 1000);
const sheet = (id, kind, title, created) => ({ id, kind, title, created, prompt: title, turns: [], text: '', files: [], seed: 1 });

test('start shows standing by and three jobs at rest', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  const start = page.locator('section.start');
  assert.ok(await start.isVisible());
  assert.equal(await start.locator('.scene.scene-standby').count(), 1);
  const h = start.locator('h3.echo');
  assert.equal(await h.innerText(), 'Standing by.');
  assert.equal(await h.getAttribute('data-t'), 'Standing by.');
  assert.match(await start.locator('p').first().innerText(), /^Everything runs on this computer\. Nothing leaves it\.$/);
  assert.deepEqual(await start.locator('ul.jobs button.job').evaluateAll(b => b.map(x => x.dataset.job)), ['talk', 'draw', 'write']);
  assert.deepEqual(await start.locator('.job b').allInnerTexts(), ['Talk it through', 'Draw', 'Write it down']);
  assert.equal(await page.locator('.card > .stars').count(), 1);
  assert.match(await page.locator('.card > .stars').evaluate(e => e.style.getPropertyValue('--sky')), /radial-gradient/);
  assert.equal(await page.locator('.card > .grain').count(), 1);
  await page.screenshot({ path: `${SHOTS}/dropdown-start.png` });
  // an answer takes the start away
  await page.fill('#q', 'hi');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card:not([data-state="rest"])');
  assert.ok(!(await start.isVisible()));
});

test('today lists only today\'s sheets, newest first, max 3', async () => {
  const sheets = [
    sheet('y', 'ask', 'Yesterday one', todayAt(0, 0) - 3600),
    sheet('a', 'ask', 'First', todayAt(0, 1)), sheet('b', 'draw', 'Second', todayAt(0, 2)),
    sheet('c', 'listen', 'Third', todayAt(0, 3)), sheet('d', 'ask', 'Fourth', todayAt(0, 4)),
  ];
  const page = await open({ ...READY, replies: { list_sheets: sheets } });
  await page.waitForSelector('ul.today button.row');
  const rows = page.locator('ul.today button.row');
  assert.deepEqual(await rows.evaluateAll(r => r.map(x => x.dataset.id)), ['d', 'c', 'b']);
  assert.equal(await rows.first().locator('.when').innerText(), '00:04');
  assert.equal(await rows.first().locator('svg.ic').count(), 1);
  await rows.nth(1).click();
  assert.deepEqual((await calls(page, 'open_sheets')).at(-1)[1], { view: 'sessions' });
});

test('nothing to list today: no list, and a bad reply is no error', async () => {
  for (const r of [[], null, { error: 'no' }]) {
    const page = await open({ ...READY, replies: { list_sheets: r } });
    await page.waitForSelector('.foot .state:text("Ready")');
    assert.equal(await page.locator('ul.today button.row').count(), 0);
    assert.ok(await page.locator('section.start').isVisible());
  }
});

test('draw job flips Enter to draw, write job asks for a recording', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('.job[data-job="draw"]');
  assert.equal(await page.getAttribute('.card', 'data-mode'), 'draw');
  assert.equal(await page.getAttribute('#q', 'placeholder'), 'Describe a picture');
  assert.equal(await page.getAttribute('#draw', 'aria-pressed'), 'true');
  assert.ok(await page.evaluate(() => document.activeElement.id === 'q'));
  await page.click('.job[data-job="write"]');
  assert.equal(await page.getAttribute('#q', 'placeholder'), 'Paste a recording\'s path, or drop it here');
  assert.equal(await page.locator('.foot .ready').innerText(), 'Wilco writes it out');
  assert.ok(await page.evaluate(() => document.activeElement.id === 'q'));
  await page.fill('#q', 'hello there');
  assert.notEqual(await page.getAttribute('#send', 'aria-label'), 'Write it out', 'words typed: a question again');
  await page.fill('#q', '/tmp/call.mp3');
  assert.equal(await page.locator('.chip').innerText(), 'call.mp3');
  assert.equal(await page.getAttribute('#send', 'aria-label'), 'Write it out');
  await page.locator('.chip .x').click();
  await page.click('.job[data-job="write"]');
  await page.click('.job[data-job="talk"]');
  assert.equal(await page.getAttribute('#q', 'placeholder'), 'Describe a picture');
});

test('talk job does what the microphone does', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('.job[data-job="talk"]');
  await page.waitForTimeout(100);
  assert.deepEqual((await calls(page, 'record')).map(c => c[1].talk), [true]);
});

test('long sheet title ellipsizes', async () => {
  const long = 'A very long title '.repeat(30);
  const page = await open({ ...READY, replies: { list_sheets: [sheet('a', 'ask', long, todayAt(0, 5))] } });
  await page.waitForSelector('ul.today button.row');
  const t = page.locator('ul.today .row .title');
  assert.ok(await t.evaluate(e => e.scrollWidth > e.clientWidth));
  assert.equal(await t.evaluate(e => getComputedStyle(e).textOverflow), 'ellipsis');
  assert.equal(await t.textContent(), long);
  const b = await page.locator('.card').boundingBox();
  assert.ok(b.width <= 400.5);
});

/* the conversation: the trail of steps, actions, the log line */
const st = (page, kind) => page.locator(`.turn:not(.was) .trail .st[data-kind="${kind}"]`);
test('the trail: one tile per step with its kind icon; only the running one is red', async () => {
  const page = await open({ ...READY, pieces: [] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await page.fill('#q', 'Hello?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Thinking")');
  const rows = () => page.locator('.turn:not(.was) ol.trail > li.st').allInnerTexts();
  assert.match((await rows())[0], /^Read your question/);
  assert.equal(await page.locator('.turn .radio').count(), 0, 'no "Wilco." on the steps');
  assert.equal(await page.locator('.trail .st.now').count(), 1);
  assert.equal(await page.locator('.trail .bar').count(), 0);
  await push(page, { line: LINE('Loading', 'minicpm5 · 42%') });
  await page.waitForSelector('.trail .st:nth-child(2)');
  assert.match((await rows())[1], /^Loading MiniCPM5 into the graphics card\n42%$/);
  assert.equal(await page.locator('.trail .st.now').count(), 1, 'only the running step');
  assert.equal(await page.locator('.trail .st:nth-child(2)').getAttribute('class'), 'st now');
  assert.equal(await page.evaluate(() => document.querySelector('.st.now .bar i').style.getPropertyValue('--p')), '0.42');
  const tile = k => st(page, k).locator('.tile').evaluate(e => [getComputedStyle(e).color, getComputedStyle(e).boxShadow]);
  const red = 'rgb(224, 72, 61)';
  assert.equal((await tile('load'))[0], red, 'the running icon is red');
  assert.match((await tile('load'))[1], /224, 72, 61/, 'with a red ring');
  assert.notEqual((await tile('read'))[0], red, 'done steps stay quiet');
  // the fill eases over .3s: poll until both visible wings are red
  await page.waitForFunction(() => { const f = [...document.querySelectorAll('.h .wing')].filter(w => w.getBoundingClientRect().width).map(w => getComputedStyle(w).fill); return f.length === 1 && f.every(c => c === 'rgb(224, 72, 61)'); }, null, { timeout: 5000 });
  await push(page, { line: { state: 'Ready', detail: 'minicpm5 in memory', level: 'rest', text: '' } });
  await page.waitForFunction(() => !document.querySelector('.st[data-kind="load"].now'));
  assert.match((await rows())[1], /^Loaded MiniCPM5 into the graphics card\n\d+\.\d s$/);
  // thoughts stream into the thinking step, as text
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Thinking', text: 'Rust uses <b>every</b> core' }));
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Thinking', text: ', so the fan' }));
  await page.waitForSelector('.st[data-kind="think"].now');
  assert.equal(await st(page, 'think').locator('.thought').textContent(), 'Rust uses <b>every</b> core, so the fan');
  assert.equal(await page.locator('.trail .thought b').count(), 0, 'markup stays text');
  assert.ok(await st(page, 'think').locator('.thought').isVisible(), 'open while it thinks');
  assert.ok(await st(page, 'think').locator('.thought .caret').isVisible(), 'with the red caret');
  assert.match(await st(page, 'think').innerText(), /^Thinking it through/);
  assert.equal(await page.locator('.foot .state').evaluate(e => getComputedStyle(e).color), red, 'the live word is red');
  await page.screenshot({ path: `${SHOTS}/dropdown-working.png` });
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Words', text: 'Hi' }));
  await page.waitForSelector('.st[data-kind="write"].now');
  assert.match(await st(page, 'write').innerText(), /^Writing the answer/);
  assert.ok(await st(page, 'think').locator('.thought').isHidden(), 'the thoughts fold once it writes');
  assert.equal(await page.locator('.trail .st.now').count(), 1);
  const icons = await page.locator('.turn:not(.was) .trail .st .tile').evaluateAll(t => t.map(e => e.dataset.i));
  assert.deepEqual(icons, ['scan', 'cpu', 'bulb', 'pen']);
});

test('a long thought keeps only its newest part, so streaming stays cheap', async () => {
  const page = await open({ ...READY, pieces: [] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'Hard one');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.ask);
  await page.evaluate(() => { for (let i = 0; i < 5000; i++) window.__ch.ask.onmessage({ kind: 'Thinking', text: `${i % 10}bcdefghij` }); window.__ch.ask.onmessage({ kind: 'Thinking', text: 'END' }); });
  const t = await st(page, 'think').locator('.thought').textContent();
  assert.equal(t.length, 2000);
  assert.ok(t.endsWith('9bcdefghijEND'), 'the newest words stay');
});

test('a finished trail folds into one line that opens again', async () => {
  const page = await open({ ...READY, pieces: [{ kind: 'Thinking', text: 'hmm' }, ...words('Paris.'), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'Capital of France?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  const done = page.locator('.turn:not(.was) button.done');
  assert.ok(await done.isVisible());
  assert.match(await done.innerText(), /^Worked (<1|\d+) s: thought (<1|\d+) s, wrote$/);
  assert.equal(await done.getAttribute('aria-expanded'), 'false');
  assert.ok(await page.locator('.turn:not(.was) .trail').isHidden(), 'folded');
  await page.screenshot({ path: `${SHOTS}/dropdown-answered-trail.png` });
  await done.click();
  assert.equal(await done.getAttribute('aria-expanded'), 'true');
  assert.ok(await page.locator('.turn:not(.was) .trail').isVisible());
  assert.equal(await page.locator('.turn:not(.was) .trail .st').count(), 3);
  // the thoughts come back too, a tap away
  await st(page, 'think').locator('.fold').click();
  assert.equal(await st(page, 'think').locator('.thought').textContent(), 'hmm');
  assert.ok(await st(page, 'think').locator('.thought').isVisible());
  await done.click();
  assert.ok(await page.locator('.turn:not(.was) .trail').isHidden());
  // it keeps working once the turn moves up
  await page.fill('#q', 'And Spain?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2 && document.querySelector('.card').dataset.state === 'answered');
  const old = page.locator('.past .turn button.done');
  await old.click();
  assert.ok(await page.locator('.past .turn .trail').isVisible());
});

test('log line signs off with model, time, over', async () => {
  const page = await answered();
  assert.match(await page.locator('.turn:not(.was) .log').innerText(), /^\S+, (<1|\d+) s, over$/);
  assert.deepEqual(await page.locator('.turn:not(.was) .acts button').allInnerTexts(), ['Read aloud', 'Copy', 'Again']);
  await page.screenshot({ path: `${SHOTS}/dropdown-answered-acts.png` });
});

test('copy puts the answer on the clipboard', async () => {
  const page = await answered();
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.locator('.turn:not(.was) .copy').click();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), 'Paris is **the** capital.');
});

test('again asks the same question once more, in place of the answer', async () => {
  const page = await answered();
  await page.click('#again');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2 && document.querySelector('.card').dataset.state === 'answered');
  const [, [, second]] = await calls(page, 'ask');
  assert.deepEqual(second.messages, [['user', 'Capital of France?']], 'the question is not doubled');
});

test('again after a failed answer keeps the earlier good pair in the conversation', async () => {
  const page = await answered('One.');
  await page.evaluate(() => { window.__replies = { ask: { error: 'boom' } }; });
  await page.fill('#q', 'two');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => document.querySelector('.turn:not(.was) .trail .st.fail'));
  await page.evaluate(() => { window.__replies = {}; });
  await page.click('#again');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 3);
  const [, , [, third]] = await calls(page, 'ask');
  assert.deepEqual(third.messages, [['user', 'Capital of France?'], ['assistant', 'One.'], ['user', 'two']]);
});

test('a model that is not in the crew shows the wing, not a broken image', async () => {
  const page = await open({ ...READY, model: 'my-own-model', pieces: [...words('Hi.'), { kind: 'Done' }] });
  await page.fill('#q', 'one');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.turn:not(.was) .who .face').isHidden(), true);
  assert.equal(await page.locator('.turn:not(.was) .who .wing').isVisible(), true);
  assert.deepEqual(await page.locator('.turn:not(.was) .who .disc').evaluate(e => [e.offsetWidth, e.offsetHeight]), [28, 28]);
  assert.equal(await page.locator('.turn:not(.was) .who .name').innerText(), 'my-own', 'the short id');
});

test('the answer is headed by the crew member: face, name and line, never "Wilco"', async () => {
  const page = await open({ ...READY, model: 'qwen3.6-35b-a3b-fast', pieces: [...words('Hi.'), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'one');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  const who = page.locator('.turn:not(.was) .who');
  assert.equal(await who.locator('.face').isVisible(), true);
  assert.match(await who.locator('.face').getAttribute('src'), /face-qwen36\.webp$/);
  assert.equal(await who.locator('.wing').isHidden(), true);
  assert.deepEqual(await who.locator('.face').evaluate(e => [e.width, e.height]), [28, 28]);
  assert.equal(await who.locator('.name').innerText(), 'Qwen3.6');
  assert.equal(await who.locator('.line').innerText(), 'The old sheriff');
  assert.doesNotMatch(await page.locator('.turn:not(.was)').innerText(), /Wilco/);
});

const ROOM = 'No room on the graphics card for qwen3.6.';
test('a step that failed for room on the card offers to unload the biggest other model, then goes on', async () => {
  const lfm = { ...RUN.lfm, state: 'Ready', progress: null, gpu: 2 * GB, ram: 1 * GB };
  const page = await open({ ...READY, model: QWEN.id, pieces: [], replies: SHELF });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await push(page, { running: [RUN.mini, lfm, { ...RUN.qwen, gpu: 3 * GB }] });
  await page.fill('#q', 'Hello?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.ask);
  await page.evaluate(t => window.__ch.ask.onmessage({ kind: 'Failed', text: t }), ROOM);
  const fail = page.locator('.turn:not(.was) .trail .st.fail');
  await fail.waitFor();
  assert.match(await fail.innerText(), new RegExp(ROOM));
  assert.equal(await fail.locator('.tile').getAttribute('data-i'), 'x');
  assert.equal(await fail.locator('.t').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  assert.deepEqual(await page.locator('.turn:not(.was) .trail .st').evaluateAll(l => l.map(e => e.className)), ['st', 'st fail'], 'its own row, after the step that was running');
  assert.match(await st(page, 'read').innerText(), /^Read your question/);
  assert.deepEqual(await fail.locator('.fix button').allInnerTexts(), ['Unload LFM3 and go on'], 'the needed one stays; no Use memory without a way to');
  await page.screenshot({ path: `${SHOTS}/dropdown-trail-fail.png` });
  await fail.locator('.fix button').click();
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: LFM.id }]);
  assert.deepEqual((await asks(page))[1][1].messages, [['user', 'Hello?']], 'asked again, once');
});

test('a failure that is not about room, or with nothing else loaded, offers no unload', async () => {
  const page = await open({ ...READY, model: QWEN.id, pieces: [] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await push(page, { running: [RUN.mini] });
  await page.fill('#q', 'Hello?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.ask);
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Failed', text: 'boom' }));
  await page.waitForSelector('.trail .st.fail');
  assert.equal(await page.locator('.trail .fix').count(), 0);
  await page.fill('#q', 'Again?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  await page.evaluate(t => window.__ch.ask.onmessage({ kind: 'Failed', text: t }), ROOM);
  await page.waitForSelector('.turn:not(.was) .trail .st.fail');
  assert.equal(await page.locator('.turn:not(.was) .trail .fix button').allInnerTexts().then(t => t.join()), 'Unload MiniCPM5 and go on');
  // a fix belongs to the newest turn only
  assert.equal(await page.locator('.past .fix').count(), 0);
});

test('the picker button shows the small face beside the name', async () => {
  const page = await open({ ...READY, replies: SHELF });
  await page.waitForSelector('#pick:not([hidden])');
  const img = page.locator('#pick img.face');
  assert.match(await img.getAttribute('src'), /face-minicpm5\.webp$/);
  assert.deepEqual(await img.evaluate(e => [e.width, e.height]), [20, 20]);
  assert.equal(await page.locator('#pick').innerText(), 'MiniCPM5');
});

/* the live states of the panel: listening in the field, drawing steps, failures in words */
test('dictating puts the voice inside the field', async () => {
  const page = await open(PARIS);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('#mic');
  await page.waitForFunction(() => window.__ch.record);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  assert.equal(await page.evaluate(() => !!document.querySelector('.field #live')), true);
  assert.ok(await page.locator('.field #live').isVisible());
  assert.equal(await page.locator('#q').isHidden(), true, 'the words give way to the voice');
  await heard(page);
  await page.waitForFunction(() => document.querySelector('#q').value);
  assert.equal(await page.evaluate(() => !!document.querySelector('.field #live')), false, 'back out of the field');
});

test('go ahead label while listening, with the elapsed time and what was heard', async () => {
  const page = await talking(PARIS);
  assert.equal(await page.locator('.who.hear b').innerText(), 'Go ahead.');
  assert.match(await page.locator('.who.hear').innerText(), /I'm listening/);
  await page.waitForFunction(() => /^0:0[1-9]$/.test(document.querySelector('.who.hear time').textContent));
  await heard(page, 'What is the weather like on the coast');
  assert.equal(await page.locator('.who.hear').isHidden(), true, 'gone once it is heard');
  assert.equal(await page.locator('.heard').textContent(), 'What is the weather like on the coast');
});

test('drawing shows its steps in the trail, with a square picture card under them', async () => {
  const page = await drawing('a lighthouse');
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Waiting', text: 'Starting the drawing engine' }));
  await page.evaluate(() => window.__ch.draw.onmessage({ kind: 'Step', done: 3, total: 8 }));
  await page.waitForFunction(() => /^Drawing, step 3 of 8/.test(document.querySelector('.turn:not(.was) .st[data-kind="draw"]')?.innerText));
  assert.equal(await st(page, 'draw').getAttribute('class'), 'st now');
  assert.equal(await st(page, 'draw').locator('.tile').getAttribute('data-i'), 'brush');
  assert.equal(await st(page, 'wake').locator('.tile').getAttribute('data-i'), 'cpu');
  assert.match(await st(page, 'wake').innerText(), /^Woke the drawing engine/);
  assert.equal(await page.evaluate(() => document.querySelector('.st[data-kind="draw"] .bar i').style.getPropertyValue('--p')), '0.375');
  assert.ok(await page.locator('.turn:not(.was) .who').isVisible());
  assert.equal(await page.locator('.turn:not(.was) .who .name').innerText(), 'The drawing engine');
  const [w, h, r] = await page.locator('figure.drawing').evaluate(e => { const b = e.getBoundingClientRect(); return [b.width, b.height, getComputedStyle(e).borderRadius]; });
  assert.ok(Math.abs(w - h) < 1, 'one to one');
  assert.equal(r, '10px');
  assert.ok(await page.locator('.field #stop').isVisible());
  await DONE_PIC(page);
  await page.waitForSelector('.card[data-state="drawn"]');
  assert.match(await page.locator('.turn:not(.was) button.done').innerText(), /^Worked (<1|\d+) s: woke the engine, drew$/);
});

test('failed load shows a red step with the reason, and the wing drops', async () => {
  const page = await open({ ...READY, pieces: [] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__ch.now);
  await page.fill('#q', 'Hello?');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.foot .state:text("Thinking")');
  await push(page, { line: LINE('Loading', 'minicpm5 · 42%') });
  await page.waitForSelector('.trail .st:nth-child(2)');
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Failed', text: 'minicpm5 did not fit in the graphics card' }));
  await page.waitForSelector('.trail .st.fail');
  const li = page.locator('.trail .st.fail .t');
  assert.match(await li.innerText(), /minicpm5 did not fit in the graphics card/);
  assert.equal(await li.evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  assert.ok(await li.isVisible(), 'the steps stay in view after a failure');
  assert.equal(await page.getAttribute('.card', 'data-fail'), 'yes');
});

/* the panel's popovers: the model picker and the machine */
const openPick = async (extra = {}, script = {}) => {
  const page = await open({ ...READY, ...script, replies: { ...SHELF, ...extra } });
  await page.waitForSelector('#pick:not([hidden])');
  await page.click('#pick');
  await page.waitForSelector('.pick-pop .opt');
  return page;
};

test('picker is the crew: Aboard and Asleep, a face and one button on every row', async () => {
  const page = await openPick();
  await page.waitForFunction(() => window.__ch.now);
  await push(page, NOW);
  assert.deepEqual(await page.locator('.pick-pop .g').allInnerTexts(), ['Aboard', 'Asleep']);
  assert.deepEqual(await page.locator('.pick-pop .mrow').evaluateAll(r => r.map(x => x.dataset.id || x.querySelector('.opt').dataset.id)), [MINI.id, LFM.id, QWEN.id]);
  const mini = page.locator(`.pick-pop .mrow:has(.opt[data-id="${MINI.id}"])`);
  assert.deepEqual(await mini.locator('img.face').evaluate(e => [e.width, e.height]), [32, 32]);
  assert.match(await mini.locator('.opt').innerText(), /MiniCPM5\s*Answers\s*Split with memory, 9\.0 GB/);
  assert.equal(await mini.locator('.opt').getAttribute('aria-pressed'), 'true');
  assert.equal((await mini.locator('.tog').innerText()).trim(), 'Unload');
  const lfm = page.locator(`.pick-pop .mrow:has(.opt[data-id="${LFM.id}"])`);
  assert.match(await lfm.locator('.opt').innerText(), /Loading, 42%/);
  assert.equal(await lfm.locator('.opt .r').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  assert.equal((await lfm.locator('.tog').innerText()).trim(), 'Stop');
  const qwen = page.locator(`.pick-pop .mrow:has(.opt[data-id="${QWEN.id}"])`);
  assert.match(await qwen.locator('.opt').innerText(), /Qwen3\.6[\s\S]*Careful, 21\.3 GB, Split with memory/);
  assert.equal((await qwen.locator('.tog').innerText()).trim(), 'Load');
  // the picker's meter is the hold's heading and its thin total line, no rows (the crew is the picker's rows)
  assert.match(await page.locator('.pick-pop .cargo[data-hold="gpu"] .hh').innerText(), /^Graphics card\s+1\.4 of 4\.0 GB used$/);
  assert.match(await page.locator('.pick-pop .cargo[data-hold="ram"] .hh').innerText(), /^Memory\s+12\.0 of 31\.0 GB used$/);
  assert.equal(await page.locator('.pick-pop .cargo .cr').count(), 0);
  assert.equal(await page.locator('.pick-pop .cargo .ttl i.l').count(), 1, 'the loading one red on the line');
  assert.equal(await page.getAttribute('#pick', 'aria-expanded'), 'true');
  await page.screenshot({ path: `${SHOTS}/dropdown-pick.png` });
});

test('every picker row says quietly what the model can do, from its facts', async () => {
  const page = await openPick();
  await page.waitForFunction(() => window.__ch.now);
  await push(page, NOW);
  const line = id => page.locator(`.pick-pop .opt[data-id="${id}"] .n .f`);
  assert.equal(await line(MINI.id).innerText(), 'Uses tools, English and Chinese');
  assert.equal(await line(QWEN.id).innerText(), 'Sees pictures, uses tools');
  assert.equal(await line(LFM.id).count(), 0, 'no facts, no line');
  assert.equal(await line(MINI.id).evaluate(e => getComputedStyle(e).whiteSpace), 'nowrap');
});

test('a question in a language the model does not list gets a note and an offer of one that does', async () => {
  // the backend says which job it checked: a job with no model of its own is talk's
  const page = await open({ ...READY, replies: { ...SHELF, language_check: { language: 'Greek', role: 'talk-careful', model: MINI.id, offer: LFM.id } } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'Τι ώρα είναι;');
  await page.press('#q', 'Enter');
  const note = page.locator('.turn:not(.was) .lang');
  await note.waitFor();
  assert.deepEqual((await calls(page, 'language_check'))[0][1], { text: 'Τι ώρα είναι;', role: 'talk' });
  assert.equal(await note.locator('span').innerText(), 'MiniCPM5 does not list Greek.');
  await note.locator('button:text("Use LFM3 instead")').click();
  assert.deepEqual((await calls(page, 'use_for'))[0][1], { role: 'talk-careful', id: LFM.id });
  await page.waitForSelector('.turn:not(.was) .lang span:text("LFM3 answers from now on.")');
  assert.equal(await note.locator('button').count(), 0);
  // a model that lists it, or a language that cannot be told: no note
  await page.evaluate(() => { window.__replies = { ...(window.__replies || {}), language_check: null }; });
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Done' }));
  await page.fill('#q', 'Hello?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'language_check').length === 2);
  assert.equal(await page.locator('.turn:not(.was) .lang').count(), 0);
});

test('no other model lists the language: the note says so, with nothing to press', async () => {
  const page = await open({ ...READY, replies: { ...SHELF, language_check: { language: 'Greek', role: 'talk', model: MINI.id, offer: null } } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', 'Τι ώρα είναι;');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.turn:not(.was) .lang');
  assert.equal(await page.locator('.turn:not(.was) .lang').innerText(), 'MiniCPM5 does not list Greek, and no other model here does.');
  assert.equal(await page.locator('.turn:not(.was) .lang button').count(), 0);
});

test('unknown model gets the wing, not a broken image', async () => {
  const mine = choice('my-own-model', GB, 'Fits on the graphics card, fast');
  const roles = structuredClone(ROLES);
  roles.roles[0].choices = [mine, MINI];
  const page = await openPick({ roles });
  const opt = page.locator('.pick-pop .opt[data-id="my-own-model"]');
  assert.equal(await opt.locator('img').count(), 0);
  assert.equal(await opt.locator('svg.wing').count(), 1);
});

test('Load, Unload and Stop call the engine for that model, and the button waits for the call', async () => {
  const page = await openPick();
  await page.waitForFunction(() => window.__ch.now);
  await push(page, NOW);
  const tog = id => page.locator(`.pick-pop .mrow:has(.opt[data-id="${id}"]) .tog`);
  await tog(QWEN.id).click();
  await tog(MINI.id).click();
  await tog(LFM.id).click();
  assert.deepEqual((await calls(page, 'load')).map(c => c[1]), [{ id: QWEN.id }]);
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: MINI.id }, { id: LFM.id }]);
  assert.equal(await page.locator('.pick-pop').isVisible(), true, 'the picker stays open');
  assert.equal((await calls(page, 'use_for')).length, 0, 'a button is not a row click');
});

test('Unload all unloads every loaded model one at a time, and the buttons wait', async () => {
  const page = await openPick();
  await page.waitForFunction(() => window.__ch.now);
  await push(page, { ...NOW, running: [RUN.mini, { ...RUN.qwen, state: 'Ready', act: unload(QWEN.id) }, RUN.lfm] });
  await page.evaluate(() => { window.__hold = 'unload'; });
  await page.click('.pick-pop .unload-all');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'unload').length === 1);
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: MINI.id }], 'one call at a time');
  assert.equal(await page.locator('.pick-pop .unload-all').isDisabled(), true);
  assert.equal(await page.locator(`.pick-pop .tog[data-id="${MINI.id}"]`).isDisabled(), true);
  await page.evaluate(() => window.__release());
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'unload').length === 2);
  await page.evaluate(() => { window.__hold = null; window.__release(); });
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: MINI.id }, { id: QWEN.id }], 'loaded ones only, the loading one is left');
});

test('the picker takes each button from the backend: none for the model answering now; the voice and others are aboard', async () => {
  const page = await openPick();
  await page.waitForFunction(() => window.__ch.now);
  const answering = { ...RUN.mini, act: null, text: 'Ready. Answering now: Unload comes back when the answer ends' };
  const voice = { kind: 'voice', id: 'voice', name: 'The voice', state: 'Ready', progress: null, text: 'Ready on the processor', gpu: 0, ram: 0, act: { label: 'Unload', cmd: 'stop_voice', id: 'voice' } };
  const other = { kind: 'model', id: 'my-test-model', name: 'my-test-model', state: 'Ready', progress: null, text: 'Ready', gpu: 0, ram: 2 * GB, act: unload('my-test-model') };
  await push(page, { ...NOW, running: [answering, voice, other] });
  assert.equal(await page.locator(`.pick-pop .tog[data-id="${MINI.id}"]`).count(), 0, 'no Unload while it answers');
  await page.waitForSelector('.pick-pop .opt[data-id="voice"]');
  await page.click('.pick-pop .tog[data-id="voice"]');
  assert.equal((await calls(page, 'stop_voice')).length, 1);
  assert.equal(await page.locator('.pick-pop .tog[data-id="my-test-model"]').count(), 1, 'a model with no job is aboard too');
  await page.click('.pick-pop .unload-all');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'unload'));
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: 'my-test-model' }], 'rows with no unload are skipped');
});

test('a model leaving memory has no button; a failed load says so and offers Try again', async () => {
  const page = await openPick();
  await page.waitForFunction(() => window.__ch.now);
  const leaving = { ...RUN.mini, state: 'Unloading', text: 'Leaving memory', act: null };
  const failed = { ...RUN.lfm, state: 'Failed', progress: null, text: 'Could not load. out of memory', act: { label: 'Try again', cmd: 'load', id: LFM.id } };
  await push(page, { ...NOW, running: [leaving, failed] });
  const mini = page.locator(`.pick-pop .mrow:has(.opt[data-id="${MINI.id}"])`);
  assert.match(await mini.innerText(), /Leaving memory/);
  assert.equal(await mini.locator('.tog').count(), 0);
  const lfm = page.locator(`.pick-pop .mrow:has(.opt[data-id="${LFM.id}"])`);
  assert.match(await lfm.locator('.opt').innerText(), /Could not load/);
  assert.equal(await lfm.locator('.opt .r').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  assert.equal(await page.locator('.pick-pop .g').first().innerText(), 'Aboard');
  await lfm.locator('.tog').click();
  assert.equal((await lfm.locator('.tog').innerText()).trim(), 'Try again');
  assert.deepEqual((await calls(page, 'load')).map(c => c[1]), [{ id: LFM.id }]);
});

test('a refused Load says why and the button comes back', async () => {
  const page = await openPick({ load: { error: 'No room on the graphics card for qwen3.6.' } });
  await page.waitForFunction(() => window.__ch.now);
  await push(page, NOW);
  const tog = page.locator(`.pick-pop .mrow:has(.opt[data-id="${QWEN.id}"]) .tog`);
  await tog.click();
  await page.waitForSelector('.foot .state:text("Not done")');
  assert.match(await page.locator('footer.foot').innerText(), /No room on the graphics card/);
  await page.waitForFunction(q => !document.querySelector(q).disabled, `.pick-pop .mrow:has(.opt[data-id="${QWEN.id}"]) .tog`);
});

test('All models opens the Models sheet', async () => {
  const page = await openPick();
  await page.click('.pick-pop .to-models');
  assert.deepEqual((await calls(page, 'open_sheets')).pop()[1], { view: 'models' });
  assert.equal(await page.locator('.pick-pop').isHidden(), true);
});

test('picking a row calls use_for with its job, and closes', async () => {
  const page = await openPick();
  await page.waitForFunction(() => window.__ch.now);
  await push(page, NOW);
  await page.locator('.pick-pop .opt[data-id="lfm3-1.7b"]').click();
  assert.deepEqual((await calls(page, 'use_for'))[0][1], { role: 'talk', id: LFM.id });
  assert.equal(await page.locator('.pick-pop').isHidden(), true);
  await page.click('#pick');
  await page.waitForSelector('.pick-pop .opt');
  await page.locator(`.pick-pop .opt[data-id="${QWEN.id}"]`).click();
  assert.deepEqual((await calls(page, 'use_for'))[1][1], { role: 'talk-careful', id: QWEN.id });
});

test('gemma-4-e2b and gemma-4-26b are told apart', async () => {
  const e2b = choice('gemma-4-e2b-it-Q4_0', GB, 'Fits on the graphics card, fast'), big = choice('gemma-4-26b-a4b', 15 * GB, 'Part on the graphics card, slower');
  const roles = structuredClone(ROLES);
  roles.roles[0].choices = [e2b, big];
  roles.roles[0].current = e2b.id;
  const page = await openPick({ roles });
  assert.deepEqual(await page.locator('.pick-pop .opt b').allInnerTexts().then(a => a.slice(0, 2).map(t => t.trim())), ['Gemma 4 E2BAnswers', 'Gemma 4 26B']);
});

test('Esc and a click away close the popovers', async () => {
  const page = await openPick();
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('.pick-pop').isHidden(), true);
  assert.equal((await calls(page, 'hide_panel')).length, 0, 'Esc closed the popover, not the panel');
  await page.click('#models');
  assert.equal(await page.locator('.machine-pop').isVisible(), true);
  await page.click('#pick');
  assert.equal(await page.locator('.machine-pop').isHidden(), true, 'one popover at a time');
  await page.click('.h .mark');
  assert.equal(await page.locator('.pick-pop').isHidden(), true);
});

/* the machine popover is the cargo hold (s14 B): per memory a heading and a thin total line, then a row per thing
   in it, its face beside its own bar, never in it; the loading one red with the room still to come outlined */
const MACHINE = { cards: [], ram: 0, cpu: '', threads: 0, heat: { gpu_c: 64, cpu_c: 71 }, power: { plugged: true, battery: null, profile: 'Balanced' } };
const openMachine = async (n = NOW, script = {}) => {
  const page = await open({ ...READY, ...script, replies: { ...SHELF, this_computer: MACHINE } });
  await page.waitForFunction(() => window.__ch.now);
  await push(page, n);
  await page.click('#models');
  await page.locator('.machine-pop .x').waitFor();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'models'));
  return page;
};
const RED = 'rgb(224, 72, 61)';

test('machine popover: a hold per memory, a row per model with its face beside its own bar, heat and power', async () => {
  const page = await openMachine();
  const pop = page.locator('.machine-pop');
  const card = pop.locator('.cargo[data-hold="gpu"]'), mem = pop.locator('.cargo[data-hold="ram"]');
  await card.locator(`.cr[data-id="${LFM.id}"]`).waitFor();
  assert.match(await card.locator('.hh').innerText(), /^Graphics card\s+1\.4 of 4\.0 GB used$/);
  assert.match(await mem.locator('.hh').innerText(), /^Memory\s+12\.0 of 31\.0 GB used$/);
  assert.ok(await card.locator('.ttl i').count() >= 2, 'a thin total line under the heading');
  // MiniCPM5 sits in both holds: its face beside its bar, at full size, and its size
  const mini = card.locator(`.cr[data-id="${MINI.id}"]`);
  assert.deepEqual(await mini.locator('img.face').evaluate(e => [e.width, e.height]), [28, 28]);
  assert.equal(await pop.locator('.lane img, .lane svg, .ttl img').count(), 0, 'no face inside a bar');
  assert.match(await mini.innerText(), /MiniCPM5\s*Answers what you type[\s\S]*1\.0 GB/);
  assert.match(await mem.locator(`.cr[data-id="${MINI.id}"]`).innerText(), /8\.0 GB/);
  assert.equal(await mini.locator('.lane i').first().evaluate(e => e.style.width), '25%', 'its bar against the whole card');
  // the one loading: red, the room still to come outlined, Loading n%
  const lfm = card.locator(`.cr[data-id="${LFM.id}"]`);
  assert.match(await lfm.innerText(), /LFM3\s*Loading, 42%[\s\S]*516 MB of 1\.2 GB/);
  assert.equal(await lfm.locator('.top span').first().evaluate(e => getComputedStyle(e).color), RED);
  assert.equal(await lfm.locator('.lane i:not(.res)').evaluate(e => getComputedStyle(e).backgroundColor), RED);
  assert.match(await lfm.locator('.lane i.res').evaluate(e => getComputedStyle(e).boxShadow), /rgb\(224, 72, 61\)/);
  assert.equal(await lfm.locator('img.face').evaluate(e => getComputedStyle(e).boxShadow.includes('224, 72, 61')), true, 'its face ringed red');
  // the rest: the desktop, and free room with what is left once the loading one is in
  assert.match(await mem.locator('.cr.oth').innerText(), /Desktop and other programs\s*4\.0 GB/);
  assert.match(await card.locator('.cr.fr').innerText(), /Free\s*about 1\.9 GB once LFM3 is in\s*2\.6 GB/);
  assert.match(await mem.locator('.cr.fr').innerText(), /^Free\s*19\.0 GB$/);
  assert.match(await pop.locator('.x').innerText(), /Processor 71 °C\. Graphics card 64 °C\. Plugged in, Balanced\./);
  // what holds no memory (asleep, a download) keeps its one button under the holds
  assert.deepEqual(await pop.locator('.run').evaluateAll(r => r.map(x => x.dataset.id)), [QWEN.id]);
  assert.equal(await pop.locator('.g').innerText(), 'Asleep', 'under its own small heading');
  await page.screenshot({ path: `${SHOTS}/dropdown-machine.png` });
  // Unload and Stop on the row
  assert.equal(await lfm.locator('button.act').getAttribute('aria-label'), 'Stop');
  await mini.locator('button.act').click();
  await lfm.locator('button.act').click();
  assert.deepEqual((await calls(page, 'unload')).map(c => c[1]), [{ id: MINI.id }, { id: LFM.id }]);
  await pop.locator('button.to-computer').click();
  assert.deepEqual((await calls(page, 'open_sheets')).pop()[1], { view: 'computer' });
  await page.click('#models');
  await pop.locator('button.to-models').click();
  assert.deepEqual((await calls(page, 'open_sheets')).pop()[1], { view: 'models' });
});

test('a model split across card and memory keeps its shares while it loads, the desktop row holds still, and estimates say about', async () => {
  // truth: the desktop holds 0.4 GB of the card and 4 GB of memory; MiniCPM5 (9.1 GB) takes 3.6 GB of the card and 5.5 GB of memory
  const at = p => ({ ...NOW, running: [{ ...RUN.mini, state: 'Loading', progress: p, text: `Loading, ${p * 100}%`, gpu: 0, ram: 0 }],
    memory: { gpu_total: 4 * GB, gpu_used: 0.4 * GB + p * 3.6 * GB, ram_total: 31 * GB, ram_used: 4 * GB + p * 5.5 * GB } });
  const page = await openMachine(at(0.05));
  const read = async () => {
    await page.waitForFunction(() => document.querySelector('.machine-pop .cr.live'));
    const t = sel => page.locator(sel).innerText();
    return { card: await t(`.machine-pop .cargo[data-hold="gpu"] .cr[data-id="${MINI.id}"] .gb`), mem: await t(`.machine-pop .cargo[data-hold="ram"] .cr[data-id="${MINI.id}"] .gb`),
      desk: await t('.machine-pop .cargo[data-hold="gpu"] .cr.oth .gb'), deskMem: await t('.machine-pop .cargo[data-hold="ram"] .cr.oth .gb'), free: await t('.machine-pop .cargo[data-hold="gpu"] .cr.fr') };
  };
  const seen = [];
  for (const p of [0.05, 0.5, 0.9]) {
    await push(page, at(p));
    await page.waitForFunction(p => document.querySelector('.machine-pop .cr.live')?.textContent.includes(`${Math.round(p * 100)}%`), p);
    seen.push(await read());
  }
  for (const r of seen) {
    assert.match(r.card, /^about .* of 3\.6 GB$/, r.card);
    assert.match(r.mem, /^about .* of 5\.5 GB$/, r.mem);
    assert.equal(r.desk, '410 MB');
    assert.equal(r.deskMem, '4.0 GB');
    assert.match(r.free, /about/);
  }
  // in: the backend's own numbers, no about
  await push(page, { ...at(1), running: [{ ...RUN.mini, gpu: 3.6 * GB, ram: 5.5 * GB }] });
  await page.waitForFunction(() => !document.querySelector('.machine-pop .cr.live'));
  assert.equal(await page.locator(`.machine-pop .cargo[data-hold="gpu"] .cr[data-id="${MINI.id}"] .gb`).innerText(), '3.6 GB');
  assert.doesNotMatch(await page.locator('.machine-pop').innerText(), /about/);
});

test('a loading model of unknown size still shows, in words, in the first hold', async () => {
  const odd = { ...RUN.lfm, id: 'never-heard-of-it', name: 'never-heard-of-it' };
  const page = await openMachine({ ...NOW, running: [odd] });
  const row = page.locator('.machine-pop .cargo[data-hold="gpu"] .cr[data-id="never-heard-of-it"]');
  await row.waitFor();
  assert.match(await row.innerText(), /Loading, 42%/);
  assert.equal(await row.locator('.gb').innerText(), '');
  assert.equal(await row.locator('.lane i.res').count(), 0);
  assert.equal(await page.locator('.machine-pop .cargo[data-hold="ram"] .cr[data-id="never-heard-of-it"]').count(), 0);
  assert.doesNotMatch(await page.locator('.machine-pop').innerText(), /NaN|undefined/);
});

test('no graphics card says so, and nothing null is printed', async () => {
  const page = await open({ ...READY, replies: SHELF });
  await page.waitForFunction(() => window.__ch.now);
  await push(page, { ...NOW, memory: { ram_used: 12 * GB, ram_total: 31 * GB, gpu_used: null, gpu_total: null } });
  await page.evaluate(() => { window.__replies = { this_computer: { heat: { gpu_c: null, cpu_c: null }, power: { plugged: null, battery: null, profile: null } } }; });
  await page.click('#models');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'this_computer'));
  const t = await page.locator('.machine-pop').innerText();
  assert.match(t, /No graphics card found/);
  assert.match(t, /12\.0 of 31\.0 GB used/);
  assert.equal(await page.locator('.machine-pop .cargo').count(), 1);
  assert.doesNotMatch(t, /NaN|null|undefined|°C|Plugged/);
});

test('many models aboard stay readable: a full row and face each, the popover scrolls', async () => {
  const ids = ['minicpm5-15b-a2.5b', 'lfm3-1.7b', 'qwen3.6-35b-a3b', 'gemma-4-26b-a4b', 'nanbeige-3b', 'gemma-4-e2b-it', 'my-own-model-with-a-very-long-name-Q4_K_M'];
  const running = ids.map((id, i) => ({ kind: 'model', id, name: id, state: 'Ready', progress: null, text: 'Ready', gpu: 0, ram: (i + 1) * 0.6 * GB, act: unload(id) }));
  const page = await openMachine({ ...NOW, running, memory: { ...MEMORY, gpu_used: 0.4 * GB } });
  const rows = page.locator('.machine-pop .cargo[data-hold="ram"] .cr[data-id]');
  await page.waitForFunction(() => document.querySelectorAll('.machine-pop .cargo[data-hold="ram"] .cr[data-id]').length === 7);
  const boxes = await rows.evaluateAll(r => r.map(x => { const b = x.getBoundingClientRect(), f = x.firstElementChild.getBoundingClientRect(); return [b.top, b.bottom, b.height, f.width]; }));
  for (let i = 1; i < boxes.length; i++) assert.ok(boxes[i][0] >= boxes[i - 1][1] - 0.5, 'rows do not overlap');
  for (const b of boxes) { assert.ok(b[2] >= 28, 'a full row'); assert.ok(b[3] >= 24, 'a full face'); }
  assert.equal(await page.locator('.machine-pop .cargo[data-hold="ram"] .cr[data-id] svg.wing').count(), 1, 'one not in the crew: the wing');
  const name = page.locator(`.machine-pop .cr[data-id="${ids[6]}"] .top b`);
  assert.equal(await name.evaluate(e => getComputedStyle(e).textOverflow), 'ellipsis');
  const pop = await page.locator('.machine-pop').boundingBox();
  assert.ok(pop.y + pop.height <= (await page.evaluate(() => innerHeight)) - 8, 'the popover ends above the bottom');
  assert.equal(await page.locator('.machine-pop').evaluate(e => getComputedStyle(e).overflowY), 'auto');
});

test('with reduced motion the holds hold still, and a loading row still says so in words', async () => {
  const page = await openMachine(NOW, { reduce: true });
  await page.locator(`.machine-pop .cr[data-id="${LFM.id}"]`).waitFor();
  assert.equal(await page.evaluate(() => document.querySelector('.machine-pop').getAnimations({ subtree: true }).length), 0);
  assert.match(await page.locator(`.machine-pop .cr[data-id="${LFM.id}"]`).innerText(), /Loading, 42%/);
});

test('a refused pick says why and the picker is read again', async () => {
  const page = await openPick({ use_for: { error: 'lfm3-1.7b cannot do that.' } });
  const before = (await calls(page, 'roles')).length;
  await page.locator('.pick-pop .opt[data-id="lfm3-1.7b"]').first().click();
  await page.waitForSelector('.foot .state:text("Not done")');
  assert.match(await page.locator('.foot .detail').innerText(), /cannot do that/);
  await page.waitForFunction(n => window.__calls.filter(c => c[0] === 'roles').length > n, before);
});

/* the field holds every tool (s12 A, B; s11 footer): "+" and "/", Draw as a toggle, chips for what is
   added, icon buttons with a label on hover, and a quiet footer */
const FLUX = { id: 'flux3-image-klein', size: GB, roles: ['draw'], state: { kind: 'Unloaded' }, inputs: [], context: 0 };
const TOOLED = { ...READY, pieces: [...words('A cat.'), { kind: 'Done' }], replies: { roles: ROLES, models: [...SHELF.models, FLUX] } };
async function tooled(script = TOOLED) {
  const page = await open(script);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => document.querySelector('#pick').textContent === 'MiniCPM5');
  return page;
}
const menuRows = page => page.locator('#tools .mi b').allInnerTexts();

test('no hint line: every button in the field is an icon with a label and its key', async () => {
  const page = await tooled();
  assert.equal(await page.locator('#hint').count(), 0);
  assert.doesNotMatch(await page.locator('.card').innerText(), /Enter will|instead/);
  for (const [id, label, key] of [['add', 'Add', '/'], ['draw', 'Draw', 'Tab'], ['mic', 'Dictate', ''], ['voice', 'Talk out loud', 'Ctrl Space'],
    ['sheets', 'History', ''], ['fresh', 'New conversation', 'Ctrl N'], ['models', 'Models', ''], ['full', 'Open the full app', '']]) {
    const b = page.locator(`#${id}`);
    assert.equal(await b.getAttribute('aria-label'), label, id);
    assert.equal(await b.locator('svg.ic').count(), 1, `${id} is an icon`);
    assert.ok(!(await b.locator('.tip').isVisible()), `${id}: no label until hovered`);
    await b.hover();
    assert.equal(await b.locator('.tip').innerText(), key ? `${label}${key}` : label, id);
    assert.equal(await b.locator('.tip kbd').count(), key ? 1 : 0, id);
  }
  await page.locator('#draw').hover();
  const [tipBox, card] = [await page.locator('#draw .tip').boundingBox(), await page.locator('.card').boundingBox()];
  assert.ok(tipBox.y + tipBox.height <= (await page.locator('#draw').boundingBox()).y, 'the label sits above the button');
  assert.ok(tipBox.x >= card.x, 'inside the card');
  await page.locator('#fresh').hover();
  const fresh = await page.locator('#fresh .tip').boundingBox();
  assert.ok(fresh.x + fresh.width <= card.x + card.width, 'the last label stays inside the card');
  await page.screenshot({ path: `${SHOTS}/dropdown-field.png` });
});

// every button on show in the panel that carries no icon, face or picture; a job's row and a
// model's row are rows of facts (job, model, state, size) that open or choose, not word buttons
const textOnly = page => page.$$eval('.card button:not(.job-line, .option)', bs => bs
  .filter(b => b.checkVisibility() && !b.querySelector('svg, img, i'))
  .map(b => `${b.id || b.className}: ${b.textContent.trim()}`));
test('no text-only buttons anywhere in the panel: at rest, answered, the menu, the popovers, Models, first run', async () => {
  const page = await tooled({ ...TOOLED, replies: { ...TOOLED.replies, list_sheets: [{ id: 's1', kind: 'ask', title: 'Fox', created: Date.now() / 1000 }] } });
  await push(page, { ...NOW, running: [RUN.mini, RUN.lfm, RUN.qwen, RUN.dl], missing: [{ job: 'Draws pictures', text: 'Not yet.', fix: { label: 'Get the drawing engine', cmd: 'get_draw_engine', id: '' } }] });
  const seen = [];
  const look = async where => seen.push(...(await textOnly(page)).map(t => `${where}: ${t}`));
  await look('rest');
  await page.click('#add');
  await look('menu');
  await page.keyboard.press('Escape');
  await page.fill('#q', 'hi');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  await look('answered');
  await page.click('#pick');
  await page.waitForSelector('.pick-pop .opt');
  await look('picker');
  await page.keyboard.press('Escape');
  await page.click('button#models');
  await look('machine');
  await page.click('#jobs');
  await page.waitForSelector('.card[data-view="models"] .board .job');
  await look('models');
  await page.locator('.job[data-role="talk"] button.job-line').click();
  await look('models chooser');
  await page.locator('.job[data-role="voice"] button.job-line').click();
  await look('voice chooser');
  await page.close();
  const first = await openFirst();
  seen.push(...(await textOnly(first)).map(t => `first run: ${t}`));
  await first.click('#starter');
  seen.push(...(await textOnly(first)).map(t => `first run getting: ${t}`));
  assert.deepEqual(seen, []);
});

test('"/" at the start opens the menu: Add and Do, who does each, its key; typing filters, arrows and Enter pick', async () => {
  const page = await tooled();
  await page.fill('#q', '/');
  assert.ok(await page.locator('#tools').isVisible());
  assert.deepEqual(await page.locator('#tools .g').allInnerTexts(), ['Add', 'Do']);
  assert.deepEqual(await menuRows(page), ['Photo or screenshot', 'Recording to write out', 'Draw', 'Talk out loud']);
  assert.deepEqual(await page.locator('#tools .mi .n span').allInnerTexts(),
    ['Qwen3.6 looks at it', 'Cohere Transcribe writes every word', 'FLUX paints what you describe', 'Say it, hear the answer']);
  assert.deepEqual(await page.locator('#tools .mi kbd').allInnerTexts(), ['Ctrl V', '/rec', 'Tab', 'Ctrl Space']);
  assert.equal(await page.getAttribute('#q', 'aria-expanded'), 'true');
  await page.screenshot({ path: `${SHOTS}/dropdown-menu.png` });
  await page.type('#q', 're');
  assert.deepEqual(await menuRows(page), ['Recording to write out']);
  await page.fill('#q', '/d');
  assert.deepEqual(await menuRows(page), ['Draw']);
  await page.press('#q', 'Enter');
  assert.ok(await page.locator('#tools').isHidden());
  assert.equal(await page.inputValue('#q'), '', 'the "/" words go');
  assert.equal(await page.getAttribute('#draw', 'aria-pressed'), 'true');
  assert.equal((await calls(page, 'draw')).length + (await calls(page, 'ask')).length, 0, 'Enter picked, nothing sent');
  // arrows move, Esc closes only the menu
  await page.fill('#q', '/');
  await page.press('#q', 'ArrowDown');
  await page.press('#q', 'ArrowDown');
  assert.equal(await page.locator('#tools .mi[aria-selected="true"] b').innerText(), 'Draw');
  await page.press('#q', 'ArrowUp');
  assert.equal(await page.locator('#tools .mi[aria-selected="true"] b').innerText(), 'Recording to write out');
  await page.press('#q', 'Escape');
  assert.ok(await page.locator('#tools').isHidden());
  assert.equal((await calls(page, 'hide_panel')).length, 0, 'the panel stays');
  // a path is not a menu
  await page.fill('#q', '/home/u/notes.txt');
  assert.ok(await page.locator('#tools').isHidden());
  // words starting with "/" that name no tool are a question, sent as typed
  await page.fill('#q', '');
  await choose(page, 'ask');
  await page.fill('#q', '/');
  assert.ok(!(await page.locator('#send').isVisible()), 'picking from the menu: nothing to send yet');
  for (const q of ['/etc is full', '/zzz']) {
    await page.fill('#q', q);
    assert.ok(await page.locator('#tools').isHidden(), q);
    assert.ok(await page.locator('#send').isVisible(), q);
  }
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.equal((await calls(page, 'ask'))[0][1].messages.at(-1)[1], '/zzz');
});

test('"+" opens the same menu; only working tools are listed', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.click('#add');
  assert.equal(await page.getAttribute('#add', 'aria-expanded'), 'true');
  assert.deepEqual(await menuRows(page), ['Recording to write out', 'Draw', 'Talk out loud'], 'no model reads pictures: no Photo');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q');
  await page.locator('#tools .mi', { hasText: 'Recording' }).click();
  assert.ok(await page.locator('#tools').isHidden());
  assert.equal(await page.getAttribute('#q', 'placeholder'), "Paste a recording's path, or drop it here");
  assert.match(await page.locator('.foot .ready').innerText(), /writes it out$/);
  await page.click('#add');
  await page.click('.h .mark');
  assert.ok(await page.locator('#tools').isHidden(), 'a click elsewhere closes it');
  for (const gone of ['Document', 'Read a web page', 'Use this computer']) assert.equal(await page.locator(`#tools :text("${gone}")`).count(), 0);
});

test('Draw is a toggle: lit when on; the guess lights it, Tab and Alt+Enter flip it', async () => {
  const page = await tooled();
  const lit = () => page.getAttribute('#draw', 'aria-pressed');
  assert.equal(await lit(), 'false');
  await page.click('#draw');
  assert.equal(await lit(), 'true');
  assert.equal(await page.getAttribute('.card', 'data-mode'), 'draw');
  assert.equal(await page.getAttribute('#q', 'placeholder'), 'Describe a picture');
  assert.equal(await page.locator('.foot .ready').innerText(), 'FLUX draws it');
  await page.click('#draw');
  assert.equal(await lit(), 'false');
  assert.equal(await page.locator('.foot .ready').innerText(), 'MiniCPM5 ready');
  await page.fill('#q', 'draw a lighthouse at dusk');
  assert.equal(await lit(), 'true', 'the guess turns it on by itself');
  assert.equal(await page.getAttribute('#send', 'aria-label'), 'Draw it with FLUX');
  await page.press('#q', 'Tab');
  assert.equal(await lit(), 'false');
  assert.equal(await page.getAttribute('#send', 'aria-label'), 'Ask MiniCPM5');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q');
  await page.press('#q', 'Alt+Enter');
  assert.equal(await lit(), 'true');
  await page.click('#draw');
  assert.equal(await lit(), 'false', 'with words, Draw flips this once');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.equal((await calls(page, 'draw')).length, 0);
});

test('a recording added shows as a chip; Enter writes it out (the old Write down)', async () => {
  const page = await tooled();
  await page.fill('#q', '/rec');
  await page.press('#q', 'Enter');
  await page.fill('#q', '/home/u/Calls/monday call.mp3');
  const chip = page.locator('.field .chip');
  assert.ok(await chip.isVisible());
  assert.equal(await chip.innerText(), 'monday call.mp3');
  assert.equal(await chip.locator('svg.ic').count(), 2, 'its icon and its x');
  assert.equal(await page.inputValue('#q'), '');
  assert.ok(await page.locator('#send').isVisible(), 'Send, for what was added');
  assert.equal(await page.getAttribute('#send', 'aria-label'), 'Write it out');
  assert.ok(!(await page.locator('#draw').isVisible()), 'the chip takes the tools\' place');
  assert.equal(await page.locator('.foot .ready').innerText(), 'Cohere Transcribe writes it out');
  await page.screenshot({ path: `${SHOTS}/dropdown-chip.png` });
  await chip.locator('.x').click();
  assert.ok(await chip.isHidden(), 'x takes it away');
  assert.equal((await calls(page, 'listen_file')).length, 0);
  await page.fill('#q', '/home/u/Calls/monday call.mp3');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.listen_file);
  assert.equal((await calls(page, 'listen_file'))[0][1].path, '/home/u/Calls/monday call.mp3');
  assert.ok(await chip.isHidden());
  assert.equal(await page.locator('.me').innerText(), 'monday call.mp3');
});

test('a photo or a screenshot added goes with the question to the model that reads pictures', async () => {
  const page = await tooled();
  await page.fill('#q', '/home/u/Pictures/receipt.png');
  assert.equal(await page.locator('.chip').innerText(), 'receipt.png');
  assert.equal(await page.locator('.foot .ready').innerText(), 'Qwen3.6 looks at it');
  await page.fill('#q', 'what is the total?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  let [[, args]] = await calls(page, 'ask');
  assert.deepEqual([args.picture, args.image, args.messages.at(-1)[1]], [true, '/home/u/Pictures/receipt.png', 'what is the total?']);
  await page.waitForSelector('.card[data-state="answered"]');
  // Ctrl V: a screenshot from the clipboard
  await page.focus('#q');
  await page.evaluate(() => {
    const c = document.createElement('canvas'); c.width = c.height = 4;
    const bytes = Uint8Array.from(atob(c.toDataURL('image/png').split(',')[1]), x => x.charCodeAt(0));
    const dt = new DataTransfer();
    dt.items.add(new File([bytes], 'image.png', { type: 'image/png' }));
    document.querySelector('#q').dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
  });
  await page.waitForSelector('.chip:not([hidden])');
  assert.equal(await page.locator('.chip').innerText(), 'Screenshot');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  args = (await calls(page, 'ask'))[1][1];
  assert.match(args.image, /^data:image\/png;base64,/);
  assert.equal(args.messages.at(-1)[1], 'What is in this picture?', 'a picture alone is asked about');
  await page.waitForSelector('.card[data-state="answered"]');
});

test('with no model that reads pictures, a picture path stays words and a pasted picture says why', async () => {
  const page = await open(READY);
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.fill('#q', '/home/u/a.png');
  assert.ok(await page.locator('.chip').isHidden());
  await page.fill('#q', '');
  await page.evaluate(() => {
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(8)], 'image.png', { type: 'image/png' }));
    document.querySelector('#q').dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
  });
  await page.waitForSelector('.foot .state:text("Not added")');
  assert.match(await page.locator('.foot .detail').innerText(), /No model here reads pictures/);
});

test('the round button: talk out loud when empty, Send with words, Stop while it works', async () => {
  const page = await tooled({ ...TOOLED, pieces: [...words(...Array.from({ length: 30 }, (_, i) => `w${i} `)), { kind: 'Done' }] });
  const shown = async () => (await Promise.all(['#voice', '#send', '#stop'].map(s => page.locator(s).isVisible()))).map(Number).join('');
  assert.equal(await shown(), '100');
  assert.equal(await page.getAttribute('#voice', 'aria-label'), 'Talk out loud');
  await page.fill('#q', 'hello');
  assert.equal(await shown(), '010');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="asking"]');
  assert.equal(await shown(), '001');
  await page.click('#stop');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await shown(), '100');
  // the round button starts the spoken conversation (hands free)
  await page.click('#voice');
  await page.waitForFunction(() => window.__ch.record);
  assert.equal((await calls(page, 'record'))[0][1].talk, true);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  assert.equal(await page.getAttribute('.card', 'data-talk'), 'listening');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Done', text: 'And Spain?' }));
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  assert.equal((await calls(page, 'ask'))[1][1].speak, true, 'answered aloud');
});

test('the microphone types what is said into the field', async () => {
  const page = await tooled();
  await page.fill('#q', 'Translate');
  await page.click('#mic');
  await page.waitForFunction(() => window.__ch.record);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  assert.equal(await page.getAttribute('#mic', 'aria-pressed'), 'true');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Done', text: 'good morning to French' }));
  await page.waitForFunction(() => document.querySelector('#q').value === 'Translate good morning to French');
  assert.equal((await calls(page, 'ask')).length, 0, 'typed, never asked');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
  assert.ok(await page.locator('#send').isVisible());
});

test('footer: who is ready with their face; History and New conversation icons; Ctrl N', async () => {
  const page = await tooled();
  const ready = page.locator('.foot .ready');
  assert.equal(await ready.innerText(), 'MiniCPM5 ready');
  assert.match(await ready.locator('img.face').getAttribute('src'), /face-minicpm5\.webp$/);
  assert.ok(await page.locator('#sheets').isVisible() && await page.locator('#fresh').isVisible());
  assert.equal(await page.locator('header.h #sheets').count(), 0, 'History lives in the footer');
  await page.click('#sheets');
  assert.deepEqual((await calls(page, 'open_sheets'))[0][1], { view: 'sessions' });
  await page.fill('#q', 'hi');
  await page.press('#q', 'Enter');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.ok(await ready.isHidden(), 'the line says what was done instead');
  await page.keyboard.press('Control+n');
  assert.equal(await page.getAttribute('.card', 'data-state'), 'rest');
  assert.equal(await page.locator('.answer').innerText(), '');
  assert.ok(await ready.isVisible());
  await page.screenshot({ path: `${SHOTS}/dropdown-footer.png` });
});

/* Task 18: the wing's menu, Talk out loud: asked for before the page listens, it still listens */
test('talk asked for before the page was ready starts listening once the engine is ready', async () => {
  const page = await open({ status: [{ kind: 'Starting', text: 'Starting the engine' }, { kind: 'Starting', text: 'Starting the engine' }, { kind: 'Ready' }], pieces: [], replies: { take_talk: true } });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'record'));
  assert.equal(await page.getAttribute('#mic', 'aria-pressed'), 'true');
  assert.ok((await calls(page, 'take_talk')).length >= 1);
});

test('talk from the menu while the panel is open listens once; nothing asked, nothing heard', async () => {
  const page = await open({ ...READY, replies: { take_talk: false } });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__events?.['talk-now']);
  await page.evaluate(() => window.__events['talk-now']());
  await page.waitForTimeout(300);
  assert.equal((await calls(page, 'record')).length, 0, 'the request was already taken');
  await page.evaluate(() => { window.__replies = { take_talk: true }; window.__events['talk-now'](); });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'record'));
});

/* Task 5 (tools): a job's steps, failures and approvals in the trail */
// Task 8: a document read into the conversation, and who reads it
const LEASE = '/home/linia/lease-2026.pdf', NOTES = '/home/linia/notes-from-call.txt', SCAN = '/home/linia/scan.pdf';
const doc = (path, pages, paged) => ({ name: path.split('/').pop(), kind: 'document', from: path, pages, paged, text_file: '' });
const SCANNED = 'This PDF is pictures of pages. Wilco cannot read those yet.';
const DOCS = {
  tools_available: [{ id: 'documents', works: true, who: 'qwen3.6-35b-a3b-fast', why: null }],
  read_document: { [LEASE]: doc(LEASE, 14, true), [NOTES]: doc(NOTES, 2, false), [SCAN]: { error: SCANNED } },
};
const PC = { id: 'computer', works: true, who: 'qwen3.6-35b-a3b', why: null, fix: null };
const WORK = { ...READY, replies: { work: 'qwen3.6-35b-a3b-fast', ...DOCS, tools_available: [...DOCS.tools_available, PC] } };
const drop = (page, ...paths) => page.evaluate(paths => window.__events['tauri://drag-drop']({ payload: { paths } }), paths);
async function startJob(page, kind = 'documents', q = 'What do I owe if I leave in March?') {
  await page.waitForSelector('.foot .state:text-matches("^(Ready|Done)$")');
  await page.evaluate(() => { window.__ch.work = null; });
  if (kind === 'computer') {
    // the private desk's tray open, the task and Enter
    if (await page.locator('.tray .pc').count() === 0) {
      await page.waitForSelector('#pc:not([hidden])');
      await page.click('#pc');
    }
    await page.fill('#q', q);
    await page.press('#q', 'Enter');
  } else {
    // the documents job: a document attached, then the question and Enter
    if (await page.locator('.tray-chip').isHidden()) {
      await page.waitForFunction(() => window.__events?.['tauri://drag-drop'] && !document.querySelector('#docs').hidden);
      await drop(page, LEASE);
      await page.waitForSelector('.tray-chip:not([hidden])');
    }
    await page.fill('#q', q);
    await page.press('#q', 'Enter');
  }
  await page.waitForFunction(() => window.__ch.work);
}
const piece = (page, ...ps) => page.evaluate(ps => ps.forEach(p => window.__ch.work.onmessage(p)), ps);
const jobTrail = page => page.locator('.turn:not(.was) .trail');
const PIC = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

test('job_steps_are_tiles_with_their_icons', async () => {
  const page = await open(WORK);
  await startJob(page);
  const [[, args]] = await calls(page, 'work');
  assert.equal(args.kind, 'documents');
  assert.deepEqual(args.messages, [['user', 'What do I owe if I leave in March?']]);
  await piece(page, { kind: 'Step', id: 'step1', tool: 'doc', text: 'Reading lease-2026.pdf, pages 4 to 6', done_text: 'Read lease-2026.pdf, pages 4 to 6' });
  await page.waitForSelector('.trail .st.now[data-kind="doc"]');
  assert.match(await jobTrail(page).locator('.st.now .t').innerText(), /^Reading lease-2026\.pdf, pages 4 to 6$/);
  await piece(page, { kind: 'StepDone', id: 'step1' },
    { kind: 'Step', id: 'step2', tool: 'globe', text: 'Getting linia.ro', done_text: 'Got linia.ro' },
    { kind: 'StepDone', id: 'step2' },
    { kind: 'Step', id: 'step3', tool: 'eye', text: 'Looking at the screen', done_text: 'Looked at the screen' },
    { kind: 'StepDone', id: 'step3' },
    { kind: 'Step', id: 'step4', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' });
  await page.waitForSelector('.trail .st.now[data-kind="monitor"]');
  assert.deepEqual(await jobTrail(page).locator('.st .tile').evaluateAll(t => t.map(e => e.dataset.i)), ['scan', 'doc', 'globe', 'eye', 'monitor']);
  assert.equal(await jobTrail(page).locator('.st.now').count(), 1, 'only the running step is red');
  assert.match(await jobTrail(page).locator('.st[data-kind="doc"] .t').innerText(), /^Read lease-2026\.pdf, pages 4 to 6$/);
  for (const k of ['doc', 'globe', 'eye', 'monitor']) assert.equal(await jobTrail(page).locator(`.st[data-kind="${k}"] .tile svg path, .st[data-kind="${k}"] .tile svg circle, .st[data-kind="${k}"] .tile svg rect`).count() > 0, true, `${k} has its icon`);
  await page.screenshot({ path: `${SHOTS}/dropdown-job-steps.png` });
});

test('a_failed_step_is_red_and_the_turn_goes_on', async () => {
  const page = await open(WORK);
  await startJob(page);
  const scan = 'This PDF is pictures of pages. Wilco cannot read those yet.';
  await piece(page, { kind: 'Step', id: 'step1', tool: 'doc', text: 'Reading scan.pdf', done_text: 'Read scan.pdf' },
    { kind: 'StepFailed', id: 'step1', text: scan });
  const fail = jobTrail(page).locator('.st.fail');
  await fail.waitFor();
  assert.equal(await fail.locator('.tile').getAttribute('data-i'), 'x');
  assert.equal(await fail.locator('.t').innerText(), scan);
  assert.equal(await fail.locator('.t').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  assert.equal(await page.getAttribute('.card', 'data-state'), 'asking', 'the turn goes on');
  await piece(page, { kind: 'Step', id: 'step2', tool: 'doc', text: 'Reading lease-2026.pdf', done_text: 'Read lease-2026.pdf' });
  await page.waitForSelector('.trail .st.now[data-kind="doc"]');
  assert.deepEqual(await jobTrail(page).locator('.st').evaluateAll(l => l.map(e => e.className)), ['st', 'st fail', 'st now']);
  await piece(page, { kind: 'StepDone', id: 'step2' }, { kind: 'Words', text: 'You owe two months.' }, { kind: 'Done' });
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.answer').innerText(), 'You owe two months.');
  await page.screenshot({ path: `${SHOTS}/dropdown-job-failed-step.png` });
});

test('go_on_sends_the_job_again', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Open the newest PDF');
  await piece(page, { kind: 'StepFailed', id: 'limit', text: 'Stopped after 12 steps', fix: 'go_on' }, { kind: 'Done' });
  await page.waitForSelector('.card[data-state="answered"]');
  const go = jobTrail(page).locator('.st.fail .fix button.btn');
  assert.ok(await go.isVisible(), 'the trail stays open with its fix');
  assert.equal(await go.innerText(), 'Go on');
  assert.equal(await go.locator('svg.ic').count(), 1);
  await go.click();
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'work').length === 2);
  const [[, a], [, b]] = await calls(page, 'work');
  assert.equal(b.kind, 'computer');
  assert.deepEqual(b.messages, a.messages, 'the same job, once more');
});

test('approval_do_it_and_enter_say_yes', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Send it');
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step1', what: 'Click Send in Firefox', note: 'Wilco cannot tell whether this is a password field', picture: PIC });
  const ask = jobTrail(page).locator('.st .approve');
  await ask.waitFor();
  assert.equal(await ask.locator('.what').innerText(), 'Click Send in Firefox');
  assert.equal(await ask.locator('.note').innerText(), 'Wilco cannot tell whether this is a password field');
  assert.equal(await ask.locator('img').getAttribute('src'), PIC);
  assert.deepEqual(await ask.locator('button').allInnerTexts(), ['Do it\nEnter', 'Not this\nEsc']);
  assert.equal(await ask.locator('button svg.ic').count(), 2, 'icons with labels');
  assert.equal(await page.evaluate(() => document.activeElement.classList.contains('approve')), true, 'the approval has the focus');
  await page.screenshot({ path: `${SHOTS}/dropdown-job-approval.png` });
  await page.waitForTimeout(600);
  await ask.locator('button', { hasText: 'Do it' }).click();
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]), [{ id: 'step1', yes: true }]);
  assert.equal(await ask.locator('button').count(), 0, 'answered once, then the buttons go');
  // the next one by Enter, on the focused approval only
  await piece(page, { kind: 'StepDone', id: 'step1' }, { kind: 'Step', id: 'step2', tool: 'monitor', text: 'Typing', done_text: 'Typed' },
    { kind: 'Approve', id: 'step2', what: 'Type in the message box' });
  await page.waitForFunction(() => document.activeElement.closest?.('.st[data-kind="monitor"]:last-child .approve'));
  await page.waitForTimeout(700);
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]), [{ id: 'step1', yes: true }, { id: 'step2', yes: true }], 'Enter twice still says yes once');
  // a newer approval makes the older one inert
  await piece(page, { kind: 'StepDone', id: 'step2' }, { kind: 'Step', id: 'step3', tool: 'monitor', text: 'Clicking A', done_text: 'Clicked A' },
    { kind: 'Approve', id: 'step3', what: 'Click A' }, { kind: 'Approve', id: 'step4', what: 'Click B' });
  await page.waitForFunction(() => document.querySelectorAll('.turn:not(.was) .trail .approve').length === 4);
  assert.equal(await jobTrail(page).locator('.approve button').count(), 2, 'only the newest asks');
  await page.waitForTimeout(700);
  await page.keyboard.press('Enter');
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]).at(-1), { id: 'step4', yes: true });
  assert.equal((await calls(page, 'approve')).length, 3);
});

test('a long address on an approval wraps inside the panel', async () => {
  const page = await open(WORK);
  await startJob(page, 'documents', 'Open the link');
  const url = 'https://evil.example/' + 'a'.repeat(400);
  await piece(page, { kind: 'Step', id: 'step1', tool: 'globe', text: 'Getting evil.example', done_text: 'Got evil.example' },
    { kind: 'Approve', id: 'step1', what: `Open evil.example: ${url}`, note: 'The model wants to open this link from the page. The address hid a name and password; they are left out.' });
  const what = jobTrail(page).locator('.approve .what');
  await what.waitFor();
  const [right, edge] = await what.evaluate(e => {
    const r = document.createRange();
    r.selectNodeContents(e);
    return [Math.max(...[...r.getClientRects()].map(c => c.right)), e.closest('.trail').getBoundingClientRect().right];
  });
  assert.ok(right <= edge + 1, `the text stays inside: ${right} > ${edge}`);
  assert.ok((await what.innerText()).startsWith('Open evil.example: '));
});

test('enter in the field never approves', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Send it');
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step1', what: 'Click Send in Firefox' });
  await jobTrail(page).locator('.approve').waitFor();
  await page.focus('#q');
  await page.waitForTimeout(700);
  await page.keyboard.press('Enter');
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'approve')).length, 0);
});

test('esc_on_approval_says_no', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Send it');
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step1', what: 'Click Send in Firefox' });
  await jobTrail(page).locator('.approve').waitFor();
  await page.keyboard.press('Escape');
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]), [{ id: 'step1', yes: false }]);
  assert.equal((await calls(page, 'stop')).length, 0, 'one Esc says no, it does not stop');
  assert.equal((await calls(page, 'hide_panel')).length, 0, 'the panel stays');
  assert.equal(await jobTrail(page).locator('.approve button').count(), 0);
  await piece(page, { kind: 'StepFailed', id: 'step1', text: 'Not done: you said no' });
  await page.waitForSelector('.trail .st.fail');
  assert.equal(await jobTrail(page).locator('.st.fail .t').innerText(), 'Not done: you said no');
});

test('typed_text_shows_in_full_as_text', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Write to Linia');
  const typed = 'Dear <b>Linia</b>,\n<img src=x onerror=alert(1)>\n' + 'the rest of a long note. '.repeat(20);
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Typing', done_text: 'Typed' },
    { kind: 'Approve', id: 'step1', what: 'Type <i>this</i> into Mail', typed });
  const ask = jobTrail(page).locator('.approve');
  await ask.waitFor();
  assert.equal(await ask.locator('.typed').textContent(), typed, 'in full');
  assert.equal(await ask.locator('.what').textContent(), 'Type <i>this</i> into Mail');
  assert.equal(await ask.locator('b, i:not(.ic), .typed img').count(), 0, 'markup stays text');
  assert.equal(await ask.locator('img').count(), 0, 'no picture given, none shown');
  const box = await ask.locator('.typed').evaluate(e => [getComputedStyle(e).whiteSpace, e.scrollHeight <= e.clientHeight + 1]);
  assert.equal(box[0], 'pre-wrap');
  assert.equal(box[1], true, 'nothing cut off');
});

test('pill_counts_documents_pages_and_actions', async () => {
  const page = await open(WORK);
  const run = async (steps, q) => {
    await startJob(page, 'documents', q);
    await piece(page, ...steps.flatMap((tool, i) => [{ kind: 'Step', id: `step${i + 1}`, tool, text: 'Doing', done_text: 'Done' }, { kind: 'StepDone', id: `step${i + 1}` }]),
      { kind: 'Words', text: 'Here.' }, { kind: 'Done' });
    await page.waitForSelector('.card[data-state="answered"]');
    return page.locator('.turn:not(.was) button.done').innerText();
  };
  assert.match(await run(['doc', 'doc', 'globe', 'eye', 'monitor', 'monitor', 'monitor', 'check'], 'one'),
    /^Worked (<1|\d+) s: read 2 documents, read a page, did 3 things on the computer, wrote$/);
  assert.match(await run(['doc', 'globe', 'globe', 'monitor'], 'two'),
    /^Worked (<1|\d+) s: read 1 document, read 2 pages, did 1 thing on the computer, wrote$/);
});

test('esc_twice_stops_the_job', async () => {
  const page = await open(WORK);
  await startJob(page);
  await piece(page, { kind: 'Step', id: 'step1', tool: 'doc', text: 'Reading lease-2026.pdf', done_text: 'Read lease-2026.pdf' });
  await page.waitForSelector('.trail .st.now');
  await page.keyboard.press('Escape');
  assert.equal((await calls(page, 'stop')).length, 0);
  assert.equal((await calls(page, 'hide_panel')).length, 0, 'Esc does not hide the panel while a job runs');
  assert.match(await page.locator('.foot').innerText(), /Esc again to stop/);
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'stop'));
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await jobTrail(page).locator('.st.fail .t').innerText(), 'Stopped', 'the running step says it stopped');
  assert.ok(await jobTrail(page).isVisible(), 'the steps so far stay in view');
});

test('typing the next question never approves, nor does the first Enter after the window comes back', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Send it');
  await page.focus('#q');
  await page.keyboard.type('next que');
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step1', what: 'Click Send in Firefox' });
  await jobTrail(page).locator('.approve').waitFor();
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q', 'the field keeps the focus while it holds words');
  await page.keyboard.type('stion');
  await page.waitForTimeout(700);
  await page.keyboard.press('Enter');
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'approve')).length, 0);
  assert.equal(await page.inputValue('#q'), 'next question', 'the words stay in the field');
  // an empty field: the window coming back gives the approval the focus, armed afresh
  await page.fill('#q', '');
  await page.waitForTimeout(700);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  assert.equal(await page.evaluate(() => document.activeElement.classList.contains('approve')), true);
  await page.keyboard.press('Enter');
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'approve')).length, 0, 'the first Enter after coming back does not approve');
  // another key in the box arms it again
  await page.waitForTimeout(700);
  await page.keyboard.press('Shift');
  await page.keyboard.press('Enter');
  assert.equal((await calls(page, 'approve')).length, 0, 'Enter right after another key does not approve');
  await page.waitForTimeout(700);
  await page.keyboard.press('Enter');
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]), [{ id: 'step1', yes: true }]);
});

test('the footer waits for the person by name, names the model, and says why an answer was refused', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, approve: { error: 'That step is not waiting for you.' } } });
  await startJob(page, 'computer', 'Send it');
  await page.waitForFunction(() => /Qwen3\.6/.test(document.querySelector('.foot').innerText));
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step1', what: 'Click Send in Firefox' });
  await page.waitForFunction(() => /Waiting for you/.test(document.querySelector('.foot').innerText));
  assert.match(await page.locator('.foot').innerText(), /Qwen3\.6/);
  await page.waitForTimeout(600);
  await jobTrail(page).locator('.approve button', { hasText: 'Do it' }).click();
  await page.waitForFunction(() => /That step is not waiting for you\./.test(document.querySelector('.foot').innerText));
});

test('the Esc again hint goes after its window, and each job starts counting afresh', async () => {
  const page = await open(WORK);
  await startJob(page);
  await piece(page, { kind: 'Step', id: 'step1', tool: 'doc', text: 'Reading', done_text: 'Read' });
  await page.keyboard.press('Escape');
  assert.match(await page.locator('.foot').innerText(), /Esc again to stop/);
  await page.waitForFunction(() => !/Esc again to stop/.test(document.querySelector('.foot').innerText), null, { timeout: 3000 });
  await page.keyboard.press('Escape');
  await piece(page, { kind: 'Done' });
  await page.waitForSelector('.card[data-state="answered"]');
  await startJob(page, 'documents', 'two');
  await page.keyboard.press('Escape');
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'stop')).length, 0, 'an Esc from the last job does not count');
});

test('a click that lands as the approval appears or moves never approves', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Send it');
  // the tray shortens the sheet, which then keeps the box in place as a row comes above it: closed,
  // the row moves the box under the pointer, which is what this is about
  await page.click('.tray .th .x');
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step1', what: 'Click Send in Firefox' });
  const doIt = jobTrail(page).locator('.approve button', { hasText: 'Do it' });
  const b = await doIt.boundingBox();
  const t0 = await page.evaluate(() => Date.now());
  await page.mouse.click(b.x + 10, b.y + 10);
  assert.ok(await page.evaluate(t => Date.now() - t, t0) < 300);
  // a press that began before the approval was there
  await page.waitForTimeout(600);
  await page.mouse.move(b.x + 10, b.y + 10);
  await page.mouse.down();
  await page.evaluate(() => { const ol = document.querySelector('.turn:not(.was) .trail'); ol.prepend(Object.assign(document.createElement('li'), { className: 'st', textContent: 'x' })); });
  await page.mouse.up();
  // the box moved under the pointer: a click right after does not count either
  await page.mouse.click(b.x + 10, b.y + 40);
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'approve')).length, 0);
  await page.waitForTimeout(600);
  await doIt.click();
  await doIt.waitFor({ state: 'detached' });
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]), [{ id: 'step1', yes: true }], 'a deliberate click, once');
});

/* Task 8 (tools): Documents in the panel: the tray, the chip, the job, the citations */
const DOCTOOLS = { ...TOOLED, replies: { ...TOOLED.replies, ...DOCS, work: 'qwen3.6-35b-a3b-fast' } };
const docRows = page => page.locator('.tray .doc');
async function docsPage(script = DOCTOOLS) {
  const page = await tooled(script);
  await page.waitForSelector('#docs:not([hidden])');
  return page;
}

test('doc_icon_and_slash_doc_open_the_tray', async () => {
  const page = await docsPage();
  const b = page.locator('#docs');
  assert.equal(await b.getAttribute('aria-label'), 'Documents');
  await b.hover();
  assert.equal(await b.locator('.tip').innerText(), 'Documents/doc');
  await b.click();
  const tray = page.locator('.tray');
  assert.ok(await tray.isVisible());
  assert.equal(await tray.locator('.th').innerText(), 'Documents');
  assert.equal(await tray.locator('.th svg.ic').count(), 2, 'its icon, and the close x');
  assert.equal(await tray.locator('button.drop').innerText(), 'Drop files here or pick them');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q');
  await page.screenshot({ path: `${SHOTS}/dropdown-docs-tray-empty.png` });
  await page.keyboard.press('Escape');
  assert.ok(await tray.isHidden(), 'Esc closes the tray first');
  assert.equal((await calls(page, 'hide_panel')).length, 0);
  // the "/" list has the row, in the Add group, after Photo
  await page.fill('#q', '/');
  assert.deepEqual(await menuRows(page), ['Photo or screenshot', 'Document', 'Recording to write out', 'Draw', 'Talk out loud']);
  assert.equal(await page.locator('#tools .mi', { hasText: 'Document' }).locator('.n span').innerText(), 'PDF, text, notes');
  assert.equal(await page.locator('#tools .mi', { hasText: 'Document' }).locator('kbd').innerText(), '/doc');
  await page.fill('#q', '/doc');
  assert.deepEqual(await menuRows(page), ['Document']);
  await page.press('#q', 'Enter');
  assert.ok(await tray.isVisible());
  assert.equal(await page.inputValue('#q'), '');
  await tray.locator('.th button').click();
  assert.ok(await tray.isHidden(), 'its x closes it');
});

test('picked_files_read_with_live_page_count', async () => {
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE] } });
  await page.click('#docs');
  await page.evaluate(() => { window.__hold = 'read_document'; });
  await page.click('.tray button.drop');
  await page.waitForFunction(() => window.__ch.read_document);
  assert.deepEqual((await calls(page, 'read_document'))[0][1].path, LEASE);
  const row = docRows(page).first();
  assert.equal(await row.locator('b').innerText(), 'lease-2026.pdf');
  assert.equal(await row.locator('.say').innerText(), 'Reading');
  await page.evaluate(() => window.__ch.read_document.onmessage({ kind: 'Page', page: 3, of: 14 }));
  assert.equal(await row.locator('.say').innerText(), 'Reading, page 3 of 14');
  assert.equal(await row.locator('.say').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'red while live');
  await page.screenshot({ path: `${SHOTS}/dropdown-docs-reading.png` });
  await page.evaluate(() => window.__release());
  await page.waitForFunction(() => document.querySelector('.tray .doc .say').textContent === '14 pages, read');
  assert.notEqual(await row.locator('.say').evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'quiet once read');
  assert.equal(await page.locator('.tray button.drop').innerText(), 'Drop more here or pick files');
});

test('a_file_that_cannot_be_read_says_why_in_its_row', async () => {
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [SCAN, NOTES] } });
  await page.click('#docs');
  await page.click('.tray button.drop');
  await page.waitForFunction(() => [...document.querySelectorAll('.tray .doc .say')].every(s => s.textContent !== 'Reading'));
  assert.deepEqual(await docRows(page).locator('b').allInnerTexts(), ['scan.pdf', 'notes-from-call.txt']);
  assert.deepEqual(await docRows(page).locator('.say').allInnerTexts(), [SCANNED, '2 parts, read']);
  assert.ok(await docRows(page).first().evaluate(e => e.classList.contains('fail')));
  assert.equal(await page.locator('.tray-chip').innerText(), '1 document', 'the other file still reads');
  // a name with letters that cannot be read
  await drop(page, '/home/linia/caf\uFFFD.pdf');
  await page.waitForFunction(() => document.querySelectorAll('.tray .doc').length === 3);
  assert.match(await docRows(page).nth(2).locator('.say').innerText(), /cannot be read\. Rename it/);
  assert.equal((await calls(page, 'read_document')).length, 2, 'never sent to be read');
  // a failed row goes with its x, and nothing is asked of the backend
  await docRows(page).first().locator('button.x').click();
  assert.deepEqual(await docRows(page).locator('b').allInnerTexts(), ['notes-from-call.txt', 'caf\uFFFD.pdf']);
  assert.equal((await calls(page, 'remove_attached')).length, 0);
});

test('chip_counts_documents_and_x_removes', async () => {
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE, NOTES] } });
  await page.click('#docs');
  await page.click('.tray button.drop');
  const chip = page.locator('.tray-chip');
  await page.waitForFunction(() => document.querySelector('.tray-chip .what').textContent === '2 documents');
  assert.equal(await chip.locator('svg.ic').count(), 2, 'the doc icon and the x');
  assert.ok(await page.locator('#draw').isHidden() && await page.locator('#docs').isHidden(), 'the chip takes the tools\' place');
  await page.fill('#q', 'What do I owe if I leave in March?');
  await page.screenshot({ path: `${SHOTS}/dropdown-docs-tray.png` });
  await docRows(page).nth(1).locator('button.x').click();
  assert.deepEqual((await calls(page, 'remove_attached')).map(c => c[1]), [{ name: 'notes-from-call.txt' }]);
  assert.equal(await chip.innerText(), '1 document');
  await chip.locator('button.x').click();
  assert.deepEqual((await calls(page, 'remove_attached')).map(c => c[1]).at(-1), { name: 'lease-2026.pdf' });
  assert.ok(await chip.isHidden());
  assert.equal(await docRows(page).count(), 0);
  assert.ok(await page.locator('#draw').isVisible());
});

test('enter_with_documents_runs_the_documents_job', async () => {
  const page = await docsPage();
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await drop(page, LEASE);
  await page.waitForSelector('.tray-chip:not([hidden])');
  await page.fill('#q', 'What do I owe if I leave in March?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'work'));
  const [[, args]] = await calls(page, 'work');
  assert.equal(args.kind, 'documents');
  assert.deepEqual(args.messages, [['user', 'What do I owe if I leave in March?']]);
  assert.equal((await calls(page, 'ask')).length, 0);
  assert.ok(await page.locator('.tray').isHidden(), 'the tray makes room for the answer');
  assert.ok(await page.locator('.tray-chip').isVisible(), 'the documents stay attached');
  // New lets them go, in the panel too
  await page.evaluate(() => window.__ch.work.onmessage({ kind: 'Done' }));
  await page.waitForSelector('.card[data-state="answered"]');
  await page.click('#fresh');
  assert.ok(await page.locator('.tray-chip').isHidden());
  assert.equal(await docRows(page).count(), 0);
  assert.equal((await calls(page, 'new_conversation')).length, 1);
});

test('citations_become_chips_and_open_the_passage', async () => {
  const passage = 'Clause 9. <b>Notice</b> of two months.';
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE, NOTES], attached_page: passage } });
  await page.click('#docs');
  await page.click('.tray button.drop');
  await page.waitForFunction(() => document.querySelector('.tray-chip .what').textContent === '2 documents');
  await page.fill('#q', 'What do I owe?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.work);
  await page.evaluate(t => { window.__ch.work.onmessage({ kind: 'Words', text: t }); window.__ch.work.onmessage({ kind: 'Done' }); },
    'Two months [lease-2026.pdf, page 4], said on the call [notes-from-call.txt, part 2]. Again [lease-2026.pdf, page 4]. Not [other.pdf, page 1].');
  await page.waitForSelector('.card[data-state="answered"]');
  const cites = page.locator('.turn:not(.was) .acts button.cite');
  assert.deepEqual(await cites.allInnerTexts(), ['lease-2026.pdf p. 4', 'notes-from-call.txt part 2'], 'one chip each, only for attached files');
  assert.equal(await cites.first().locator('svg.ic').count(), 1);
  await page.screenshot({ path: `${SHOTS}/dropdown-docs-citations.png` });
  await cites.first().click();
  assert.deepEqual((await calls(page, 'attached_page')).map(c => c[1]), [{ name: 'lease-2026.pdf', page: 4 }]);
  const tray = page.locator('.tray');
  await tray.locator('.passage').waitFor();
  assert.equal(await tray.locator('.th').innerText(), 'lease-2026.pdf p. 4');
  assert.equal(await tray.locator('.passage').textContent(), passage);
  assert.equal(await tray.locator('.passage b').count(), 0, 'document text stays text');
  await page.screenshot({ path: `${SHOTS}/dropdown-docs-passage.png` });
  await tray.locator('button', { hasText: 'Open the file' }).click();
  assert.deepEqual((await calls(page, 'open_attached')).map(c => c[1]), [{ name: 'lease-2026.pdf' }]);
  // an older answer's chips still open their passage
  await page.fill('#q', 'And the deposit?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'work').length === 2);
  await page.locator('.turn.was .acts button.cite').nth(1).click();
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'attached_page').length === 2);
  assert.deepEqual((await calls(page, 'attached_page'))[1][1], { name: 'notes-from-call.txt', page: 2 });
});

test('footer_names_who_reads', async () => {
  const page = await docsPage();
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await drop(page, LEASE);
  await page.waitForSelector('.tray-chip:not([hidden])');
  const ready = page.locator('.foot .ready');
  assert.equal(await ready.innerText(), 'Qwen3.6 reads them, slow and careful');
  assert.match(await ready.locator('img.face').getAttribute('src'), /face-qwen36\.webp$/);
  await page.fill('#q', 'hi');
  assert.equal(await page.locator('#send').getAttribute('aria-label'), 'Ask Qwen3.6');
});

test('the cited answer stays in sight when its passage opens', async () => {
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE], attached_page: 'Clause 9.\n'.repeat(30) } });
  await page.click('#docs');
  await page.click('.tray button.drop');
  await page.waitForSelector('.tray-chip:not([hidden])');
  await page.fill('#q', 'What do I owe?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.work);
  await page.evaluate(t => { window.__ch.work.onmessage({ kind: 'Words', text: t }); window.__ch.work.onmessage({ kind: 'Done' }); },
    `${'A long answer line.\n\n'.repeat(12)}Two months [lease-2026.pdf, page 4].`);
  await page.waitForSelector('.card[data-state="answered"]');
  const cite = page.locator('.turn:not(.was) .acts button.cite');
  await cite.scrollIntoViewIfNeeded();
  await cite.click();
  await page.locator('.tray .passage').waitFor();
  const [c, sh] = await Promise.all([cite.boundingBox(), page.locator('.sheet').boundingBox()]);
  assert.ok(c.y >= sh.y && c.y + c.height <= sh.y + sh.height, `the chip is in sight: ${JSON.stringify([c, sh])}`);
});

test('the start keeps its jobs whole when the documents tray opens', async () => {
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE, NOTES] } });
  await page.click('#docs');
  await page.click('.tray button.drop');
  await page.waitForFunction(() => document.querySelector('.tray-chip .what').textContent === '2 documents');
  const [j, st] = await Promise.all([page.locator('.start .jobs').boundingBox(), page.locator('.start').boundingBox()]);
  assert.ok(j.y >= st.y - 1 && j.y + j.height <= st.y + st.height + 1, `the jobs are whole: ${JSON.stringify([j, st])}`);
});

test('the header names who reads while the documents tray is open', async () => {
  const page = await docsPage();
  await page.click('#docs');
  await page.waitForFunction(() => document.querySelector('#pick').textContent === 'Qwen3.6');
  assert.match(await page.locator('#pick img.face').getAttribute('src'), /face-qwen36\.webp$/);
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => document.querySelector('#pick').textContent === 'MiniCPM5');
});

test('talk with documents attached says it answers without them', async () => {
  const page = await docsPage();
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await drop(page, LEASE);
  await page.waitForSelector('.tray-chip:not([hidden])');
  await page.click('#voice');
  await page.waitForFunction(() => window.__ch.record);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  assert.equal(await page.locator('.call .say').innerText(), 'Talk answers without the documents. Type to ask about them.');
});

test('a document being read stops from its x', async () => {
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE] } });
  await page.click('#docs');
  await page.evaluate(() => { window.__hold = 'read_document'; });
  await page.click('.tray button.drop');
  await page.waitForFunction(() => window.__ch.read_document);
  const x = docRows(page).first().locator('button.x');
  assert.ok(await x.isVisible(), 'the x stops the read');
  await x.click();
  assert.deepEqual((await calls(page, 'stop_reading')).map(c => c[1]), [{ path: LEASE }]);
  assert.equal(await docRows(page).count(), 0);
  assert.ok(await page.locator('.tray-chip').isHidden());
});

test('New stops a document being read', async () => {
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE] } });
  await page.click('#docs');
  await page.evaluate(() => { window.__hold = 'read_document'; });
  await page.click('.tray button.drop');
  await page.waitForFunction(() => window.__ch.read_document);
  await page.keyboard.press('Escape');
  await page.click('#fresh');
  assert.deepEqual((await calls(page, 'stop_reading')).map(c => c[1]), [{ path: LEASE }]);
  assert.equal(await docRows(page).count(), 0);
});

test('a mixed drop says only the documents were added', async () => {
  const page = await docsPage();
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await drop(page, LEASE, '/home/u/a.ogg');
  await page.waitForSelector('.tray-chip:not([hidden])');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Only the documents were added. Drop the others on their own.');
  // documents alone: nothing to say
  const only = await docsPage();
  await only.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await drop(only, LEASE);
  await only.waitForSelector('.tray-chip:not([hidden])');
  assert.notEqual(await only.locator('.foot .detail').innerText(), 'Only the documents were added. Drop the others on their own.');
});

test('dropped_files_open_the_tray', async () => {
  const page = await docsPage();
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await drop(page, LEASE, NOTES, '/home/u/a.ogg');
  await page.waitForFunction(() => document.querySelectorAll('.tray .doc').length === 2);
  assert.ok(await page.locator('.tray').isVisible());
  assert.deepEqual((await calls(page, 'read_document')).map(c => c[1].path), [LEASE, NOTES]);
  assert.equal((await calls(page, 'listen_file')).length, 0, 'documents only: nothing written out');
});

test('a Today row opens Sessions, never goes on in the panel', async () => {
  const today = Math.floor(Date.now() / 1000);
  const s = { ...sheet('s1', 'ask', 'Lease', today), turns: [['user', 'What do I owe?'], ['assistant', 'Two months.']], attached: [doc(LEASE, 14, true)] };
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, list_sheets: [s], reopen_sheet: s } });
  await page.locator('ul.today button.row').click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'open_sheets'));
  assert.deepEqual((await calls(page, 'open_sheets'))[0][1], { view: 'sessions' });
  assert.equal((await calls(page, 'reopen_sheet')).length, 0);
});

// Sessions' Go on and the panel's pick-up: one way in, reopen_sheet, which brings back the turns and the documents
async function goOnFromSessions(page, s) {
  await page.waitForFunction(() => window.__events?.['pick-up']);
  await page.evaluate(s => { window.__replies = { ...window.__replies, reopen_sheet: s, take_pick_up: { how: 'go-on', id: s.id, title: s.title, messages: [], prompt: '', asked: '' } }; window.__events['pick-up'](); }, s);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'reopen_sheet'));
}

test('Go on from Sessions stops a document being read', async () => {
  const s = { ...sheet('s1', 'ask', 'Lease', Math.floor(Date.now() / 1000)), turns: [['user', 'What do I owe?'], ['assistant', 'Two months.']], attached: [] };
  const page = await docsPage({ ...DOCTOOLS, replies: { ...DOCTOOLS.replies, pick_files: [LEASE] } });
  await page.click('#docs');
  await page.evaluate(() => { window.__hold = 'read_document'; });
  await page.click('.tray button.drop');
  await page.waitForFunction(() => window.__ch.read_document);
  await goOnFromSessions(page, s);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'stop_reading'));
  assert.deepEqual((await calls(page, 'stop_reading')).map(c => c[1]), [{ path: LEASE }]);
  assert.equal(await docRows(page).count(), 0);
});

test('Sessions Go on with documents: the panel holds its turns and its documents, and New still clears', async () => {
  const turns = [['user', 'What do I owe?'], ['assistant', 'Two months [lease-2026.pdf, page 4].']];
  const s = { ...sheet('s1', 'ask', 'Lease', Math.floor(Date.now() / 1000)), turns, attached: [doc(LEASE, 14, true)] };
  const page = await docsPage();
  await goOnFromSessions(page, s);
  assert.deepEqual((await calls(page, 'reopen_sheet'))[0][1], { id: 's1' });
  await page.waitForSelector('.turn.was .q');
  assert.equal(await page.locator('.turn.was .q').innerText(), 'What do I owe?');
  assert.match(await page.locator('.turn.was .a').innerText(), /^Two months/);
  assert.equal(await page.locator('.tray-chip .what').innerText(), '1 document');
  assert.equal(await page.locator('.foot .detail').innerText(), 'Lease');
  assert.equal((await calls(page, 'new_conversation')).length, 0, 'the backend keeps what it reloaded');
  await page.fill('#q', 'And the deposit?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'work'));
  assert.deepEqual((await calls(page, 'work'))[0][1].messages, [...turns, ['user', 'And the deposit?']]);
  await page.evaluate(() => window.__ch.work.onmessage({ kind: 'Done' }));
  await page.waitForSelector('.card[data-state="answered"]');
  await page.click('#fresh');
  assert.equal((await calls(page, 'new_conversation')).length, 1);
  assert.ok(await page.locator('.tray-chip').isHidden());
  assert.equal(await page.locator('.turn.was').count(), 0);
});

test('a long conversation goes on from a question, and pictures stay out of what is sent', async () => {
  const turns = [['user', 'Draw a fox'], ['picture', 'picture-1.png']];
  for (let i = 0; i < 12; i++) turns.push(['user', `q${i}`], ['assistant', `a${i}`]);
  const s = { ...sheet('s2', 'ask', 'Long', Math.floor(Date.now() / 1000)), turns: [...turns, ['assistant', 'stray']] };
  const page = await open({ ...READY, pieces: [...words('Yes.'), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await goOnFromSessions(page, s);
  await page.waitForSelector('.turn.was .q');
  await page.fill('#q', 'More?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  const sent = (await calls(page, 'ask'))[0][1].messages;
  assert.equal(sent[0][0], 'user', 'it starts on a question');
  assert.ok(sent.every(m => m[0] === 'user' || m[0] === 'assistant'), 'no picture turns');
  assert.deepEqual(sent.at(-1), ['user', 'More?']);
});

/* Task 22: Sessions hands the panel a session: Go on, Ask about it, Draw again */
test('picked up from Sessions: Go on carries the old turns, Draw again draws the same words', async () => {
  const page = await open({ ...READY, pieces: [...words('Blue.'), { kind: 'Done' }] });
  await page.waitForSelector('.foot .state:text("Ready")');
  await page.waitForFunction(() => window.__events?.['pick-up']);
  await goOnFromSessions(page, { ...sheet('sky', 'ask', 'Sky', 1), turns: [['user', 'Why blue?'], ['assistant', 'Air.']] });
  await page.waitForSelector('.foot .detail:text("Sky")');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'q');
  await page.fill('#q', 'And red?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.deepEqual((await calls(page, 'ask'))[0][1].messages, [['user', 'Why blue?'], ['assistant', 'Air.'], ['user', 'And red?']]);
  await page.evaluate(() => { window.__replies = { take_pick_up: { how: 'draw-again', title: 'Fox', messages: [], prompt: 'a red fox, ink', asked: 'a fox' } }; window.__events['pick-up'](); });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'draw'));
  assert.equal((await calls(page, 'new_conversation')).length, 0, 'a pick-up never goes through New');
  const [[, d]] = await calls(page, 'draw');
  assert.equal(d.prompt, 'a red fox, ink');
  assert.equal(d.asked, 'a fox');
});

/* Task 17: Talk out loud is a call: the crew member's face, the strands, no words on screen */
const callState = page => page.locator('.call .now').innerText();
async function calling(script = { ...TOOLED, pieces: [...words('Paris.'), { kind: 'Done' }] }) {
  const page = await tooled(script);
  await page.click('#voice');
  await page.waitForFunction(() => window.__ch.record);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  return page;
}

/* Task 10: read a web page: the consent tray, one page at a time, links only with a yes */
const ARTICLE = 'https://linia.ro/article', MOVED = 'https://linia.ro/old', NEWS = 'https://news.linia.ro/article';
const WEBPDF = 'https://linia.ro/lease-2026.pdf';
const pageOf = (url, title, words) => ({ name: title, kind: 'page', from: url, pages: 1, paged: false, words, text_file: '' });
const CONSENT = "Wilco will go to the internet once to get this page. The site sees this computer's address. Nothing you wrote here is sent.";
const WEBTOOLS = { ...TOOLED, replies: { ...TOOLED.replies, work: 'qwen3.6-35b-a3b-fast',
  tools_available: [{ id: 'documents', works: true, who: 'qwen3.6-35b-a3b-fast', why: null }, { id: 'web', works: true, who: 'qwen3.6-35b-a3b-fast', why: null }],
  read_document: DOCS.read_document,
  fetch_page: { [ARTICLE]: pageOf(ARTICLE, 'Rent in Cluj <b>2026</b>', 2300), [NEWS]: pageOf(NEWS, 'News', 120), [MOVED]: { error: { asks: NEWS, text: 'The page moved to another site.' } } } } };
async function webPage(script = WEBTOOLS) {
  const page = await tooled(script);
  await page.waitForSelector('#web:not([hidden])');
  return page;
}
const pageRows = page => page.locator('.tray .page');
const getThis = page => page.locator('.tray button', { hasText: 'Get this page' }).click();
async function got(page, url, n) {
  await page.fill('.tray input.address', url);
  await getThis(page);
  await page.waitForFunction(n => [...document.querySelectorAll('.tray .page .say')].filter(s => / read$/.test(s.textContent)).length === n, n);
}

test('nothing_is_fetched_before_get_this_page', async () => {
  const page = await webPage();
  const b = page.locator('#web');
  assert.equal(await b.getAttribute('aria-label'), 'Read a web page');
  await b.hover();
  assert.equal(await b.locator('.tip').innerText(), 'Read a web page/web');
  await b.click();
  const tray = page.locator('.tray');
  assert.equal(await tray.locator('.th').innerText(), 'Read a web page');
  assert.equal(await page.evaluate(() => document.activeElement.className), 'address', 'the address field has the focus');
  await page.fill('.tray input.address', ARTICLE);
  await page.press('.tray input.address', 'Enter');
  await page.waitForTimeout(300);
  assert.equal((await calls(page, 'fetch_page')).length, 0, 'typing and Enter fetch nothing');
  assert.equal(await page.evaluate(() => document.activeElement.innerText), 'Get this page', 'Enter goes to the button');
  await page.screenshot({ path: `${SHOTS}/dropdown-web-tray.png` });
  // Cancel: nothing is fetched and the tray closes
  await tray.locator('button', { hasText: 'Cancel' }).click();
  assert.ok(await tray.isHidden());
  // the "/" list has the row, in the Do group after Draw; /web opens the tray
  await page.fill('#q', '/');
  assert.deepEqual(await menuRows(page), ['Photo or screenshot', 'Document', 'Recording to write out', 'Draw', 'Read a web page', 'Talk out loud']);
  assert.equal(await page.locator('#tools .mi', { hasText: 'Read a web page' }).locator('.n span').innerText(), 'Open a page and ask about it');
  await page.fill('#q', '/web');
  assert.deepEqual(await menuRows(page), ['Read a web page']);
  await page.press('#q', 'Enter');
  assert.ok(await tray.isVisible());
  assert.equal(await tray.locator('input.address').inputValue(), '', 'Cancel let the address go');
  assert.equal((await calls(page, 'fetch_page')).length, 0);
  await got(page, ARTICLE, 1);
  assert.deepEqual((await calls(page, 'fetch_page')).map(c => c[1]), [{ url: ARTICLE }]);
  const row = pageRows(page).first();
  assert.equal(await row.locator('b').textContent(), 'Rent in Cluj <b>2026</b>', 'a page title stays text');
  assert.equal(await row.locator('b b').count(), 0);
  assert.equal(await row.locator('.site').innerText(), 'linia.ro');
  assert.equal(await row.locator('.say').innerText(), '2,300 words, read');
  assert.equal(await page.locator('.tray-chip .what').innerText(), '1 page');
  assert.equal(await page.locator('.foot .ready').innerText(), 'Qwen3.6 reads it, slow and careful');
  await page.screenshot({ path: `${SHOTS}/dropdown-web-page.png` });
});

test('consent_words_are_exact', async () => {
  const page = await webPage();
  await page.click('#web');
  const tray = page.locator('.tray');
  assert.equal(await tray.locator('.consent').textContent(), CONSENT);
  assert.deepEqual(await tray.locator('.ask-web button').allInnerTexts(), ['Get this page', 'Cancel']);
  for (const t of ['Get this page', 'Cancel']) assert.equal(await tray.locator('button', { hasText: t }).locator('svg.ic').count(), 1, `${t} has its icon`);
  // an empty address asks nothing of the backend
  await getThis(page);
  await page.waitForTimeout(200);
  assert.equal((await calls(page, 'fetch_page')).length, 0);
});

test('each_page_asks_again', async () => {
  const page = await webPage();
  await page.click('#web');
  await got(page, ARTICLE, 1);
  const tray = page.locator('.tray');
  // the next page: the address is empty again, and the same words and button stand before it
  assert.equal(await tray.locator('input.address').inputValue(), '');
  assert.equal(await tray.locator('.consent').textContent(), CONSENT);
  await page.fill('.tray input.address', NEWS);
  await page.press('.tray input.address', 'Enter');
  await page.waitForTimeout(300);
  assert.equal((await calls(page, 'fetch_page')).length, 1, 'the first yes does not cover the second page');
  await getThis(page);
  await page.waitForFunction(() => document.querySelectorAll('.tray .page').length === 2 && [...document.querySelectorAll('.tray .page .say')].every(s => / read$/.test(s.textContent)));
  assert.deepEqual((await calls(page, 'fetch_page')).map(c => c[1].url), [ARTICLE, NEWS]);
  assert.equal(await page.locator('.tray-chip .what').innerText(), '2 pages');
  // a row's x lets its page go
  await pageRows(page).nth(1).locator('button.x').click();
  assert.deepEqual((await calls(page, 'remove_attached')).map(c => c[1]), [{ name: 'News' }]);
  assert.equal(await page.locator('.tray-chip .what').innerText(), '1 page');
  // Enter asks the web job; the trail shows the page that was got, its full address on hover
  await page.fill('#q', 'How much notice?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.work);
  const [[, args]] = await calls(page, 'work');
  assert.equal(args.kind, 'web');
  assert.deepEqual(args.messages, [['user', 'How much notice?']]);
  const tile = jobTrail(page).locator('.st[data-kind="globe"]');
  assert.equal(await tile.count(), 1, 'one tile: the page let go is not there');
  assert.equal(await tile.locator('.t').innerText(), 'Got linia.ro/article, 2,300 words');
  assert.equal(await tile.getAttribute('title'), ARTICLE);
  // a page's tile shows once, with the question it was got for
  await page.evaluate(() => window.__ch.work.onmessage({ kind: 'Done' }));
  await page.waitForSelector('.card[data-state="answered"]');
  await page.evaluate(() => { window.__ch.work = null; });
  await page.fill('#q', 'And the deposit?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.work);
  assert.equal(await jobTrail(page).locator('.st[data-kind="globe"]').count(), 0);
});

test('redirect_to_another_site_asks_with_the_new_address', async () => {
  const page = await webPage();
  await page.click('#web');
  await page.fill('.tray input.address', MOVED);
  await getThis(page);
  const tray = page.locator('.tray');
  await tray.locator('.moved:not([hidden])').waitFor();
  assert.equal(await tray.locator('.moved').innerText(), 'The page moved to another site.');
  assert.equal(await tray.locator('input.address').inputValue(), NEWS, 'the new address, in full');
  assert.equal(await tray.locator('.consent').textContent(), CONSENT);
  assert.equal(await pageRows(page).count(), 0);
  assert.deepEqual((await calls(page, 'fetch_page')).map(c => c[1].url), [MOVED], 'not followed without a yes');
  await page.screenshot({ path: `${SHOTS}/dropdown-web-moved.png` });
  await getThis(page);
  await page.waitForFunction(() => document.querySelector('.tray .page .say')?.textContent === '120 words, read');
  assert.deepEqual((await calls(page, 'fetch_page')).map(c => c[1].url), [MOVED, NEWS]);
  assert.ok(await tray.locator('.moved').isHidden());
  // a page that cannot be got says why in its row
  await page.evaluate(() => { window.__replies = { fetch_page: { 'http://127.0.0.1/': { error: { asks: null, text: 'Wilco never opens addresses on this computer.' } } } }; });
  await got(page, 'http://127.0.0.1/', 1);
  await page.waitForFunction(() => document.querySelectorAll('.tray .page.fail').length === 1);
  assert.equal(await page.locator('.tray .page.fail .say').innerText(), 'Wilco never opens addresses on this computer.');
  assert.equal(await page.locator('.tray-chip .what').innerText(), '1 page');
});

test('open_link_shows_the_consent_card_with_the_full_address', async () => {
  const page = await webPage();
  await page.click('#web');
  await got(page, ARTICLE, 1);
  await page.fill('#q', 'What does the linked page say?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.work);
  const link = 'https://news.linia.ro/b?id=7&from=article#top';
  await piece(page, { kind: 'Step', id: 'c1', tool: 'globe', text: 'Getting news.linia.ro/b?id=7&from=article#top', done_text: 'Got news.linia.ro/b?id=7&from=article#top' },
    { kind: 'Approve', id: 'c1', what: `Open ${link}`, typed: null, note: 'The model wants to open this link from the page', picture: null });
  const box = jobTrail(page).locator('.approve');
  await box.waitFor();
  assert.equal(await box.locator('.what').textContent(), `Open ${link}`);
  assert.equal(await box.locator('.what').getAttribute('title'), `Open ${link}`);
  assert.deepEqual(await box.locator('.note').allTextContents(), ['The model wants to open this link from the page', CONSENT]);
  await page.screenshot({ path: `${SHOTS}/dropdown-web-open-link.png` });
  // the sheet scrolled to it after it appeared: a click a moment later still says yes
  await box.locator('button', { hasText: 'Do it' }).scrollIntoViewIfNeeded();
  await page.waitForTimeout(600);
  await box.locator('button', { hasText: 'Do it' }).click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'approve'));
  assert.deepEqual((await calls(page, 'approve'))[0][1], { id: 'c1', yes: true });
  assert.equal((await calls(page, 'fetch_page')).length, 1, 'the backend gets the link itself, never the tray');
});

test('computer_is_hidden_while_a_page_is_attached', async () => {
  const page = await webPage();
  const before = (await calls(page, 'tools_available')).length;
  await page.click('#web');
  // with the page held, the backend says computer does not work here
  const pc = { id: 'computer', works: false, who: null, why: 'Not in a conversation that holds a web page' };
  await page.evaluate(t => { window.__replies = { tools_available: t }; }, [...WEBTOOLS.replies.tools_available, pc]);
  await got(page, ARTICLE, 1);
  // the panel asks again, and the "/" list says why
  await page.waitForFunction(n => window.__calls.filter(c => c[0] === 'tools_available').length > n, before);
  await page.fill('#q', '/');
  await page.waitForSelector('#tools .mi', { hasText: 'Use this computer' });
  const row = page.locator('#tools .mi', { hasText: 'Use this computer' });
  assert.equal(await row.locator('.n span').innerText(), 'Not in a conversation that holds a web page');
  assert.equal(await row.getAttribute('aria-disabled'), 'true');
  await page.fill('#q', '');
  // New: the backend lets the page go only when new_conversation runs, and the list follows it
  await page.evaluate(() => { window.__hold = 'new_conversation'; });
  await page.click('#fresh');
  await page.waitForFunction(() => window.__release);
  await page.waitForTimeout(200);
  await page.evaluate(t => { window.__replies = { tools_available: t }; window.__hold = null; window.__release(); },
    [...WEBTOOLS.replies.tools_available, { ...pc, works: true, who: 'qwen3.6-35b-a3b-fast', why: null }]);
  await page.fill('#q', '/');
  await page.waitForSelector('#tools .mi:has-text("Use this computer"):not([aria-disabled="true"])');
});

test('a page with documents: citation chips for the documents only, and who reads them all', async () => {
  const page = await webPage();
  await page.waitForFunction(() => window.__events?.['tauri://drag-drop']);
  await drop(page, LEASE);
  await page.waitForSelector('.tray-chip:not([hidden])');
  await page.fill('#q', '/web');
  await page.press('#q', 'Enter');
  await got(page, ARTICLE, 1);
  assert.equal(await page.locator('.tray-chip .what').innerText(), '1 document, 1 page');
  assert.equal(await page.locator('.foot .ready').innerText(), 'Qwen3.6 reads them, slow and careful');
  await page.fill('#q', 'Notice and deposit?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.work);
  assert.equal((await calls(page, 'work'))[0][1].kind, 'web');
  await page.evaluate(t => { window.__ch.work.onmessage({ kind: 'Words', text: t }); window.__ch.work.onmessage({ kind: 'Done' }); },
    'Two months [Rent in Cluj <b>2026</b>, part 1]; the deposit [lease-2026.pdf, page 4].');
  await page.waitForSelector('.card[data-state="answered"]');
  assert.deepEqual(await page.locator('.turn:not(.was) .acts button.cite').allInnerTexts(), ['lease-2026.pdf p. 4']);
});

test('a page that moves while its tray is closed says where it went', async () => {
  const page = await webPage();
  await page.click('#web');
  await page.evaluate(() => { window.__hold = 'fetch_page'; });
  await page.fill('.tray input.address', MOVED);
  await getThis(page);
  await page.waitForFunction(() => window.__release);
  await page.keyboard.press('Escape');
  assert.ok(await page.locator('.tray').isHidden());
  await page.evaluate(() => { window.__hold = null; window.__release(); });
  await page.waitForFunction(() => /news\.linia\.ro/.test(document.querySelector('.foot').innerText));
  assert.equal(await page.locator('.foot .detail').innerText(), `The page moved to another site: ${NEWS}. Open Read a web page to get it from there.`);
  await page.click('#web');
  assert.equal(await page.locator('.tray input.address').inputValue(), NEWS);
  assert.equal(await page.locator('.tray .moved').innerText(), 'The page moved to another site.');
  assert.equal((await calls(page, 'fetch_page')).length, 1);
});

test('with no model to read them, the "/" list says why and the icons stay hidden', async () => {
  const why = 'Needs a model. Add one, such as Qwen3.6, in Models.';
  const off = id => ({ id, works: false, who: null, why });
  const page = await tooled({ ...WEBTOOLS, replies: { ...WEBTOOLS.replies, tools_available: [off('documents'), off('web')] } });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'tools_available'));
  await page.fill('#q', '/');
  await page.waitForSelector('#tools .mi');
  assert.deepEqual(await menuRows(page), ['Photo or screenshot', 'Document', 'Recording to write out', 'Draw', 'Read a web page', 'Talk out loud']);
  for (const n of ['Document', 'Read a web page']) {
    const row = page.locator('#tools .mi', { hasText: n });
    assert.equal(await row.locator('.n span').innerText(), why);
    assert.equal(await row.getAttribute('aria-disabled'), 'true');
  }
  assert.ok(await page.locator('#web').isHidden() && await page.locator('#docs').isHidden());
  await page.fill('#q', '/web');
  await page.press('#q', 'Enter');
  assert.ok(await page.locator('.tray').isHidden(), 'a row that does not work opens nothing');
});

test('reopened_session_never_refetches', async () => {
  const turns = [['user', 'How much notice?'], ['assistant', 'Two months.']];
  const s = { ...sheet('s1', 'ask', 'Rent', Math.floor(Date.now() / 1000)), turns,
    attached: [pageOf(ARTICLE, 'Rent in Cluj', 2300), { name: 'lease-2026.pdf', kind: 'document', from: WEBPDF, pages: 3, paged: true, words: 900, text_file: '' }] };
  const page = await webPage();
  await goOnFromSessions(page, s);
  await page.waitForSelector('.turn.was .q');
  assert.equal(await page.locator('.tray-chip .what').innerText(), '2 pages', 'a PDF from the web is one of the pages');
  await page.fill('#q', '/web');
  await page.press('#q', 'Enter');
  assert.deepEqual(await pageRows(page).locator('b').allInnerTexts(), ['Rent in Cluj', 'lease-2026.pdf']);
  assert.deepEqual(await pageRows(page).locator('.say').allInnerTexts(), ['2,300 words, read', '900 words, read']);
  await page.fill('#q', 'And the deposit?');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__ch.work);
  assert.equal((await calls(page, 'work'))[0][1].kind, 'web');
  assert.equal((await calls(page, 'fetch_page')).length, 0, 'the saved text answers; nothing is fetched again');
  assert.equal(await jobTrail(page).locator('.st[data-kind="globe"]').count(), 0, 'nothing was got in this turn');
  await page.evaluate(() => window.__ch.work.onmessage({ kind: 'Words', text: 'Two months [lease-2026.pdf, page 2].' }));
  await page.evaluate(() => window.__ch.work.onmessage({ kind: 'Done' }));
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.turn:not(.was) .acts button.cite').count(), 0, 'a PDF from the web has no file to open');
});

test('the round button opens the call: the face, the name, the strands, and no words on screen', async () => {
  const page = await calling();
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  assert.ok(await page.locator('.call').isVisible());
  assert.match(await page.locator('.call .whois img').getAttribute('src'), /face-minicpm5\.webp$/);
  assert.equal(await page.locator('.call .whois .echo').innerText(), 'MiniCPM5');
  assert.equal(await page.locator('.call .whois .echo').getAttribute('data-t'), 'MiniCPM5');
  assert.ok(await page.locator('.call #live').isVisible(), 'the strands are in the call');
  for (const s of ['.start', '.sheet', '.ask', '.foot', '#models']) assert.ok(await page.locator(s).isHidden(), `${s} is out of sight`);
  assert.deepEqual(await page.locator('.vctl button').allInnerTexts(), ['Mute', 'Hang up', 'Words']);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Level', level: 0.6 }));
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/dropdown-call.png` });
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  assert.ok(await page.locator('.answer').isHidden(), 'the answer is said, not shown');
  // a model the person added, not in the crew: the plain wing mark, its name from the id
  const plain = await open({ ...READY, replies: { roles: [{ role: 'talk', current: 'my-own-model-7b', options: [] }] } });
  await plain.waitForSelector('.foot .state:text("Ready")');
  await plain.click('#voice');
  assert.ok(await plain.locator('.call .whois img').isHidden());
  assert.equal(await plain.locator('.call .whois .disc svg.wing').count(), 1);
  assert.notEqual(await plain.locator('.call .whois .echo').innerText(), '');
});

test('the call says what it is doing as the backend tells it: listening, thinking, speaking', async () => {
  const page = await calling();
  assert.equal(await callState(page), "Go ahead, I'm listening");
  await heard(page);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
  assert.equal(await callState(page), 'Thinking');
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  assert.equal(await callState(page), 'Speaking');
  await voiceSays(page, { kind: 'Done' });
  assert.equal(await callState(page), "Go ahead, I'm listening");
  assert.equal(await records(page), 2, 'it listens again, as a call does');
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
});

test('Mute turns the microphone off without hanging up; unmuted, it listens again', async () => {
  const page = await calling();
  await page.click('#mute');
  assert.equal(await page.getAttribute('#mute', 'aria-pressed'), 'true');
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: false });
  // the recording ends, thrown away: nothing is asked and the call stays
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.waitForTimeout(200);
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  assert.equal(await callState(page), 'Muted');
  assert.equal((await calls(page, 'ask')).length, 0);
  assert.equal(await records(page), 1, 'muted: it does not listen');
  await page.click('#mute');
  assert.equal(await page.getAttribute('#mute', 'aria-pressed'), 'false');
  assert.equal(await records(page), 2);
  assert.equal(await callState(page), "Go ahead, I'm listening");
});

test('Hang up ends the call and leaves it on the sheet as one card', async () => {
  const page = await calling();
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  await page.click('#hangup');
  assert.equal(await page.getAttribute('.card', 'data-call'), null);
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: false }, 'the turn under the voice goes');
  assert.ok((await calls(page, 'stop')).length >= 1, 'the voice stops');
  assert.equal(await page.getAttribute('.card', 'data-talk'), null);
  assert.equal(await page.locator('.past .callc').count(), 1);
  assert.equal(await page.locator('.past .turn').count(), 0, 'one card, not a pile of turns');
  assert.equal(await page.locator('.callc .lns .ln.you p').innerText(), ASKED);
  assert.ok(await page.locator('.ask').isVisible());
  await voiceSays(page, { kind: 'Done' });
  await page.waitForTimeout(250);
  assert.equal(await records(page), 2, 'it never listens again');
});

test('a call that goes quiet hangs up by itself and says why', async () => {
  const page = await calling();
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Nothing was heard.' }));
  await page.waitForFunction(() => !document.querySelector('.card').dataset.call);
  assert.equal(await page.locator('.foot .state').innerText(), 'Not heard');
});

test('Words is on from the start: the tape; pressed, the big face and strands; pressed again, the tape', async () => {
  const page = await calling();
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.getAttribute('#peek', 'aria-pressed'), 'true');
  assert.ok(await page.locator('.call .tape').isVisible());
  assert.ok(await page.locator('.call .whois time').isVisible(), 'the clock beside the name');
  assert.equal((await page.locator('.call .whois img').boundingBox()).width, 44, 'the face a row');
  assert.ok(await page.locator('.me').isHidden(), 'the sheet stays out of the call');
  await page.click('#peek');
  assert.equal(await page.getAttribute('#peek', 'aria-pressed'), 'false');
  assert.ok(await page.locator('.call .tape').isHidden());
  assert.ok(await page.locator('.call .whois time').isHidden());
  assert.equal((await page.locator('.call .whois img').boundingBox()).width, 76, 'the big face');
  assert.ok(await page.locator('.vctl').isVisible(), 'the call goes on');
  await page.click('#peek');
  assert.ok(await page.locator('.call .tape').isVisible());
  await page.waitForFunction(() => !document.querySelector('.tape .ln.you .w'));
  assert.equal(await page.locator('.tape .ln.you p').innerText(), ASKED, 'nothing lost while it was away');
});

test('Esc closes the panel, not the call; the menu and the talk shortcut open the call too', async () => {
  const page = await calling();
  await page.keyboard.press('Escape');
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  assert.deepEqual((await calls(page, 'hide_panel')).length, 1, 'Esc closes the panel');
  await page.click('#hangup');
  // the thrown-away recording ends; then the shortcut calls again
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.keyboard.press('Control+Space');
  await page.waitForFunction(() => document.querySelector('.card').dataset.call === 'on');
  await page.click('#hangup');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.evaluate(() => { window.__replies = { take_talk: true }; window.__events['talk-now'](); });
  await page.waitForFunction(() => document.querySelector('.card').dataset.call === 'on');
});

test('the wing menu and `wilco call mute|unmute|hangup` reach the call, hidden or not', async () => {
  const page = await calling();
  await page.evaluate(() => window.__events['panel-hidden']({}));
  const say = w => page.evaluate(w => window.__events.call({ payload: w }), w);
  await say('mute');
  assert.equal(await page.getAttribute('#mute', 'aria-pressed'), 'true');
  assert.deepEqual((await calls(page, 'finish_record')).at(-1)[1], { keep: false }, 'muted: the turn listening goes');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await say('mute');
  assert.equal(await page.getAttribute('#mute', 'aria-pressed'), 'true', 'mute twice stays muted');
  await say('unmute');
  assert.equal(await page.getAttribute('#mute', 'aria-pressed'), 'false');
  assert.equal(await records(page), 2, 'unmuted, it listens');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await say('hangup');
  assert.equal(await page.getAttribute('.card', 'data-call'), null);
  assert.equal(await page.locator('.past .callc').count(), 1, 'it leaves the call card');
  // no call: nothing happens
  await say('mute');
  await say('hangup');
  assert.equal(await page.getAttribute('#mute', 'aria-pressed'), 'false');
});

test('the app is told of the call for the bar: who is on it, muted or not, and when it ends', async () => {
  const page = await calling();
  const told = () => calls(page, 'call_state').then(c => c.map(x => x[1]));
  assert.deepEqual((await told())[0], { who: null, muted: false }, 'a page just loaded has no call');
  assert.deepEqual((await told()).at(-1), { who: 'MiniCPM5', muted: false });
  await page.click('#mute');
  assert.deepEqual((await told()).at(-1), { who: 'MiniCPM5', muted: true });
  await page.click('#mute');
  assert.deepEqual((await told()).at(-1), { who: 'MiniCPM5', muted: false });
  await page.click('#hangup');
  assert.deepEqual((await told()).at(-1), { who: null, muted: false });
});

test('reduced motion: the call holds its strands still, and its words still change', async () => {
  const page = await calling({ ...TOOLED, reduce: true, pieces: [...words('Paris.'), { kind: 'Done' }] });
  const before = await page.evaluate(() => window.__raf);
  assert.equal(await callState(page), "Go ahead, I'm listening");
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Level', level: 0.8 }));
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  assert.equal(await callState(page), 'Speaking');
  await page.waitForTimeout(300);
  assert.equal(await page.evaluate(() => window.__raf), before, 'no animation frames');
});

/* Task 17 fix round 1 */
test('Mute and Unmute while it speaks keep the call; it listens once the thrown-away turn has ended', async () => {
  const page = await calling();
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  assert.equal(await records(page), 2, 'the turn under the voice');
  const old = await page.evaluateHandle(() => window.__ch.record);
  await page.click('#mute');
  await page.click('#mute');
  await page.waitForTimeout(100);
  assert.equal(await records(page), 2, 'the old turn has not ended yet: nothing new is opened');
  await voiceSays(page, { kind: 'Done' });
  await page.waitForTimeout(100);
  assert.equal(await records(page), 2);
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  await old.evaluate(ch => ch.onmessage({ kind: 'Failed', text: 'Cancelled. The recording was thrown away.' }));
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 3);
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  assert.equal(await callState(page), "Go ahead, I'm listening");
});

test('Hang up while it speaks, then the shortcut at once: the new call waits for the old turn to end', async () => {
  const page = await calling();
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  const old = await page.evaluateHandle(() => window.__ch.record);
  await page.click('#hangup');
  await page.keyboard.press('Control+Space');
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  await page.waitForTimeout(100);
  assert.equal(await records(page), 2, 'nothing new while the old turn is ending');
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on', 'not hung up while waiting');
  await old.evaluate(ch => ch.onmessage({ kind: 'Failed', text: 'Cancelled. The recording was thrown away.' }));
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 3);
  assert.equal(await callState(page), "Go ahead, I'm listening");
});

test('thinking in a call, the big face: one slow strand with the pen running along it; reduced motion holds it still', async () => {
  for (const reduce of [false, true]) {
    const page = await calling({ ...TOOLED, reduce, pieces: [] });
    await page.click('#peek');
    await heard(page);
    await page.waitForFunction(() => window.__ch.ask);
    assert.equal(await callState(page), 'Thinking');
    assert.equal(await page.getAttribute('.card', 'data-live'), 'think');
    assert.ok(await page.locator('.call #live').isVisible());
    if (!reduce) {
      assert.ok(await moving(page), 'the pen runs');
      await page.waitForTimeout(900);
      await page.screenshot({ path: `${SHOTS}/dropdown-call-thinking.png` });
    }
    else {
      assert.ok(!(await moving(page)), 'held still');
      const n = await frames(page);
      await page.waitForTimeout(300);
      assert.equal(await frames(page), n, 'no frames');
      const blank = await page.evaluate(() => { const c = document.createElement('canvas'), l = document.querySelector('#live'); c.width = l.width; c.height = l.height; return c.toDataURL(); });
      assert.notEqual(await strands(page), blank, 'drawn once');
    }
    await page.close();
  }
});

test('the call says Muted in ink, not red; Hang up is red with ink on it', async () => {
  const page = await calling();
  await page.click('#mute');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.waitForFunction(() => document.querySelector('.call .now').textContent === 'Muted');
  const [now, ink, red, x] = await page.evaluate(() => {
    const c = s => getComputedStyle(document.querySelector(s)).color;
    const probe = v => { const e = document.createElement('i'); e.style.color = `var(${v})`; document.body.append(e); const r = getComputedStyle(e).color; e.remove(); return r; };
    return [c('.call .now'), probe('--ink'), probe('--red'), c('#hangup .o')];
  });
  assert.notEqual(now, red);
  assert.equal(now, ink);
  assert.equal(x, ink);
});

test('"read this aloud" said in a call is read, and the call goes on after it', async () => {
  const page = await calling();
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await voiceSays(page, { kind: 'Done' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await heard(page, 'read this aloud');
  await page.waitForFunction(() => window.__ch.say);
  assert.equal(await callState(page), 'Speaking');
  await page.evaluate(() => window.__ch.say.onmessage({ kind: 'Done' }));
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 3);
  assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
  assert.equal(await callState(page), "Go ahead, I'm listening");
});

test('everything said in a call is asked of the talk model: never drawn, whatever Draw or the guess says, and nothing of it shows until hang up', async () => {
  for (const [pick, said] of [['Draw', 'Hello.'], ['Ask', 'Draw me a picture of a fox.']]) {
    const page = await talking(PARIS, pick);
    await heard(page, said);
    await page.waitForFunction(() => window.__calls.some(c => c[0] === 'ask'));
    assert.equal((await calls(page, 'draw')).length, 0, `${pick}: "${said}" is not drawn`);
    assert.equal((await calls(page, 'language_check')).length, 0, 'no language note in a call');
    const [[, a]] = await asks(page);
    assert.deepEqual(a.messages, [['user', said]]);
    assert.equal(a.speak, true);
    assert.equal(a.picture, false, 'the talk model answers');
    assert.equal(await page.getAttribute('.card', 'data-call'), 'on');
    for (const s of ['.sheet', '.turn .trail', '.answer', '.drawing', '.ask']) assert.ok(!(await page.locator(s).isVisible()), `${pick}: ${s} is out of sight in the call`);
    await page.waitForSelector('.card[data-state="answered"]');
    await page.click('#hangup');
    assert.equal(await page.getAttribute('.card', 'data-mode'), pick.toLowerCase(), 'the Draw choice from before the call is back');
    assert.deepEqual(await page.locator('.callc .ln p').allInnerTexts(), [said, 'Paris.'], 'the call is on the sheet after hang up');
    await page.close();
  }
});

/* Task 21: the call, live (s15 A-E) */
const SAYS = { kind: 'Sentence', text: 'One line from the house is usually sixteen amps.' };
const LONG = { ...TOOLED, pieces: [...words('One line from the house ', 'is usually sixteen amps.'), { kind: 'Done' }] };
const tape = page => page.locator('.call .tape');
const them = page => page.locator('.tape .ln:not(.you)').last();

test('the tape: your line live with a red caret, then your words; their line the pen, then the answer; each its own cut', async () => {
  const page = await calling({ ...LONG, pieces: [] });
  assert.ok(await tape(page).isVisible());
  assert.equal(await page.locator('.tape .ln.you .caret').count(), 1, 'your line is live');
  await heard(page);
  await page.waitForFunction(() => window.__ch.ask);
  await page.waitForFunction(t => document.querySelector('.tape .ln.you p').textContent === t && !document.querySelector('.tape .ln.you .w'), ASKED);
  assert.equal(await page.locator('.tape .ln.you .caret').count(), 0);
  // thinking: the slow pen on the line where the answer will be
  assert.equal(await page.locator('.tape .ln:not(.you) .pen #live').count(), 1);
  assert.equal(await page.getAttribute('.card', 'data-live'), 'think');
  await page.evaluate(() => { for (const t of ['One line from the house ', 'is usually sixteen amps.']) window.__ch.ask.onmessage({ kind: 'Words', text: t }); window.__ch.ask.onmessage({ kind: 'Done' }); });
  await voiceSays(page, SAYS);
  assert.equal(await them(page).locator('.up').innerText(), 'One line from the house is usually sixteen amps.', 'given to the voice, not said yet: faint');
  assert.equal(await page.locator('.tape .pen').count(), 0, 'the pen turned into words');
  const [you, theirs] = await page.evaluate(() => [...document.querySelectorAll('.tape .ln p')].map(p => getComputedStyle(p).fontStretch));
  assert.equal(you, '72%', 'you: the narrow cut');
  assert.equal(theirs, '100%', 'them: the regular cut');
  assert.match(await them(page).locator('time').innerText(), /^0:0\d$/);
  await page.screenshot({ path: `${SHOTS}/dropdown-call-tape.png` });
});

test('while hearing, the newest word is red; it settles into plain words', async () => {
  const page = await calling({ ...LONG, pieces: [] });
  await heard(page, 'It has one line from the house, but I want to run the saw');
  await page.waitForSelector('.tape .ln.you .w');
  // mid-landing: the words so far, the newest red with the caret after it, nothing ahead
  const [text, red, after, ahead] = await page.evaluate(() => {
    const p = document.querySelector('.tape .ln.you p'), w = p.querySelector('.w');
    return [p.textContent, w.textContent, w.nextElementSibling?.className, p.querySelectorAll('.up').length];
  });
  assert.ok('It has one line from the house, but I want to run the saw'.startsWith(text), text);
  assert.ok(text.endsWith(red), `${text} / ${red}`);
  assert.equal(after, 'caret');
  assert.equal(ahead, 0, 'not the whole sentence faint');
  await page.waitForFunction(() => !document.querySelector('.tape .ln.you .w'));
  assert.equal(await page.locator('.tape .ln.you p').innerText(), 'It has one line from the house, but I want to run the saw');
});

test('karaoke: the answer fills word by word as it is said, the word in the air red, and ends filled', async () => {
  const page = await calling(LONG);
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  await voiceSays(page, SAYS);
  await voiceSays(page, { kind: 'Spoken', words: 3 });
  assert.equal(await them(page).locator('.w').innerText(), 'from');
  assert.equal(await them(page).locator('.up').innerText(), ' the house is usually sixteen amps.');
  await voiceSays(page, { kind: 'Spoken', words: 6 });
  assert.equal(await them(page).locator('.w').innerText(), 'is');
  await voiceSays(page, { kind: 'Spoken', words: 4 });
  assert.equal(await them(page).locator('.w').innerText(), 'is', 'never back');
  assert.equal(await callState(page), 'Speaking');
  await page.screenshot({ path: `${SHOTS}/dropdown-call-karaoke.png` });
  await voiceSays(page, { kind: 'Done' });
  assert.equal(await them(page).locator('.w, .up').count(), 0, 'all said');
  assert.equal(await them(page).locator('p').innerText(), 'One line from the house is usually sixteen amps.');
});

test('cut in: a short bar where you cut in, the rest faint, "You cut in at", and only the said part is remembered', async () => {
  const page = await calling(LONG);
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await voiceSays(page, SAYS);
  await voiceSays(page, { kind: 'Spoken', words: 5 });
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'CutIn' }));
  assert.equal(await them(page).locator('.cutat').count(), 1);
  assert.equal(await them(page).locator('.cut').innerText(), 'is usually sixteen amps.');
  assert.match(await them(page).locator('small').innerText(), /^You cut in at 0:0\d$/);
  assert.equal(await page.locator('.call .say').innerText(), 'MiniCPM5 stopped to hear you');
  assert.equal(await page.locator('.tape .ln.you').count(), 2, 'your new line starts live under it');
  assert.equal(await callState(page), "Go ahead, I'm listening");
  await page.screenshot({ path: `${SHOTS}/dropdown-call-cut.png` });
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await heard(page, 'Wait, how much does it cost?');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  const [, a] = (await asks(page))[1];
  assert.deepEqual(a.messages, [['user', ASKED], ['assistant', 'One line from the house…'], ['user', 'Wait, how much does it cost?']]);
  assert.equal(await page.locator('.call .say').innerText(), '', 'the note goes once the call moves on');
  // hung up mid-answer: what was said is kept, and the call record says so
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  await voiceSays(page, SAYS);
  await voiceSays(page, { kind: 'Spoken', words: 2 });
  await page.click('#hangup');
  const [[, kept]] = await calls(page, 'keep_call_sheet');
  assert.deepEqual(kept.call.turns.map(t => [t.who, t.text, t.said]), [
    ['you', ASKED, undefined],
    ['them', 'One line from the house is usually sixteen amps.', 'One line from the house'],
    ['you', 'Wait, how much does it cost?', undefined],
    ['them', 'One line from the house is usually sixteen amps.', 'One line'],
  ]);
});

test('the call card: face, length, who talked when, the last three lines, Open and Copy; the call is kept turn by turn', async () => {
  const page = await calling({ ...TOOLED, pieces: [...words('Paris.'), { kind: 'Done' }], replies: { ...TOOLED.replies, keep_call_sheet: '2026-12-17-17-42-00' } });
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
  for (const q of [ASKED, 'And of Spain?']) {
    if (q !== ASKED) {
      await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
      await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
    }
    await heard(page, q);
    await page.waitForSelector('.card[data-state="answered"]');
    await page.waitForFunction(n => window.__calls.filter(c => c[0] === 'ask').length === n, q === ASKED ? 1 : 2);
    await speaks(page);
    await voiceSays(page, { kind: 'Sentence', text: 'Paris.' });
    await voiceSays(page, { kind: 'Spoken', words: 1 });
    await voiceSays(page, { kind: 'Done' });
  }
  await page.click('#hangup');
  const c = page.locator('.past .callc');
  assert.equal(await c.count(), 1);
  assert.match(await c.locator('img').getAttribute('src'), /face-minicpm5\.webp$/);
  assert.equal(await c.locator('.top b').innerText(), 'Call with MiniCPM5');
  assert.match(await c.locator('.top span').first().innerText(), /^\d+ s, 4 lines, \d\d:\d\d$/);
  assert.equal(await c.locator('.tile svg.ic').count(), 1);
  assert.equal(await c.locator('.mrib i:not(.y) b').count(), 2, 'their track');
  assert.equal(await c.locator('.mrib i.y b').count(), 2, 'your track');
  assert.deepEqual(await c.locator('.lns .ln p').allInnerTexts(), ['Paris.', 'And of Spain?', 'Paris.'], 'the last three lines');
  assert.equal(await c.locator('.cf').innerText(), 'Open\n1 line before');
  // kept with the conversation: per turn who, what, when and how long
  const [[, kept]] = await calls(page, 'keep_call_sheet');
  assert.equal(kept.call.model, 'minicpm5-15b-a2.5b');
  assert.equal(kept.call.turns.length, 4);
  for (const t of kept.call.turns) assert.ok(Number.isInteger(t.at) && Number.isInteger(t.ms) && t.at <= kept.call.ms, JSON.stringify(t));
  assert.deepEqual(kept.call.turns.map(t => t.who), ['you', 'them', 'you', 'them']);
  // the crew member remembers it: the next typed question carries the call
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.fill('#q', 'Write that down');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 3);
  assert.equal((await asks(page))[2][1].messages.length, 5);
  await page.waitForSelector('.card[data-state="answered"]');
  await page.screenshot({ path: `${SHOTS}/dropdown-call-card.png` });
  await c.locator('.cf .hb').click();
  assert.match(await page.evaluate(() => navigator.clipboard.readText()), /^0:\d\d You: What is the capital of France\?\n0:\d\d MiniCPM5: Paris\./);
  await c.locator('.cf .tog').click();
  assert.deepEqual((await calls(page, 'open_sheets')).at(-1)[1], { view: 'sessions', sheet: '2026-12-17-17-42-00' });
});

test('a call where nothing was said leaves no card and keeps nothing', async () => {
  const page = await calling();
  await page.click('#hangup');
  assert.equal(await page.locator('.callc').count(), 0);
  assert.equal((await calls(page, 'keep_call_sheet')).length, 0);
});

test('reduced motion: the tape still fills, your words land whole, nothing moves', async () => {
  const page = await calling({ ...LONG, reduce: true });
  const before = await frames(page);
  await heard(page, 'It has one line from the house');
  assert.equal(await page.locator('.tape .ln.you .w').count(), 0, 'no word-by-word landing');
  assert.equal(await page.locator('.tape .ln.you p').innerText(), 'It has one line from the house');
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  await voiceSays(page, SAYS);
  await voiceSays(page, { kind: 'Spoken', words: 2 });
  assert.equal(await them(page).locator('.w').innerText(), 'line', 'karaoke is a state, not motion');
  await page.waitForTimeout(300);
  assert.equal(await frames(page), before, 'no animation frames');
});

test('untrusted words on the tape and the card are text, never markup', async () => {
  const bad = '<img src=x onerror="window.__pwned=1"> hi';
  const page = await calling({ ...TOOLED, reduce: true, pieces: [...words('<b>bold</b> <img src=y onerror="window.__pwned=2">'), { kind: 'Done' }] });
  await heard(page, bad);
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await page.locator('.tape .ln.you p').innerText(), bad);
  assert.equal(await page.locator('.tape img, .tape b').count(), 0);
  await voiceSays(page, { kind: 'Done' });
  await page.click('#hangup');
  assert.equal(await page.locator('.callc .lns img, .callc .lns b').count(), 0);
  assert.equal(await page.locator('.callc .ln.you p').innerText(), bad);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});

/* Task 21 fix round 1 */
test('the words shown and remembered are the ones said: a numbered list and a code block, cut in the middle', async () => {
  const written = '1. Paris is big.\n2. See **Rome** too.\n```\nlet x = 1;\n```';
  const page = await calling({ ...TOOLED, pieces: [...words(written), { kind: 'Done' }] });
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  for (const text of ['Paris is big.', 'See Rome too.', 'The code is on the sheet.']) await voiceSays(page, { kind: 'Sentence', text });
  await voiceSays(page, { kind: 'Spoken', words: 5 });
  assert.equal(await them(page).locator('.w').innerText(), 'Rome');
  assert.equal(await them(page).locator('p').innerText(), 'Paris is big. See Rome too. The code is on the sheet.');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'CutIn' }));
  assert.equal(await them(page).locator('.cut').innerText(), 'too. The code is on the sheet.');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await heard(page, 'Why Rome?');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  assert.deepEqual((await asks(page))[1][1].messages[1], ['assistant', 'Paris is big. See Rome…']);
});

test('a model that answers aloud by itself: its words count as said once it speaks, and a cut keeps them', async () => {
  const page = await calling({ ...TOOLED, pieces: [] });
  await heard(page);
  await page.waitForFunction(() => window.__ch.ask);
  await voiceSays(page, { kind: 'Speaking', own: true });
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Words', text: 'Paris,' }));
  assert.equal(await them(page).locator('.up').innerText(), 'Paris,', 'written, its sound not started: faint');
  await voiceSays(page, { kind: 'Level', level: 0.3 });
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Words', text: ' of course' }));
  assert.equal(await them(page).locator('.up').count(), 0, 'not faint: it is being said');
  assert.equal(await them(page).locator('.w').innerText(), 'course');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'CutIn' }));
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Recording' }));
  await heard(page, 'And Spain?');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  assert.deepEqual((await asks(page))[1][1].messages[1], ['assistant', 'Paris, of course…']);
});

test('the tape band is one wave while someone talks, the pen while it thinks, flat while it waits; reduced motion draws each once', async () => {
  for (const reduce of [false, true]) {
    const page = await calling({ ...LONG, reduce, pieces: [] });
    const look = () => page.evaluate(() => [document.querySelector('.card').dataset.live ?? null, document.querySelector('#live').dataset.look, document.querySelector('#live').parentElement.className]);
    assert.deepEqual(await look(), ['listen', 'wave', 'strands']);
    await heard(page);
    await page.waitForFunction(() => window.__ch.ask);
    assert.deepEqual(await look(), ['think', 'pen', 'pen']);
    if (!reduce) assert.ok(await moving(page), 'the pen writes');
    else {
      const n = await frames(page);
      await page.waitForTimeout(300);
      assert.equal(await frames(page), n, 'held still');
      const blank = await page.evaluate(() => { const c = document.createElement('canvas'), l = document.querySelector('#live'); c.width = l.width; c.height = l.height; return c.toDataURL(); });
      assert.notEqual(await strands(page), blank, 'drawn once');
    }
    if (!reduce) await page.screenshot({ path: `${SHOTS}/dropdown-call-pen.png` });
    // the words are written and the first sentence given to the voice, nobody talks yet: flat
    await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Words', text: 'One line.' }));
    await voiceSays(page, { kind: 'Speaking', own: false });
    await voiceSays(page, { kind: 'Sentence', text: 'One line.' });
    assert.equal(await page.getAttribute('.card', 'data-live'), null);
    assert.ok(await page.locator('.call .strands').isVisible(), 'the hairline stays');
    await speaks(page);
    assert.deepEqual(await look(), ['speak', 'wave', 'strands']);
    if (!reduce) assert.ok(await moving(page), 'the wave moves with the voice');
    // the big face keeps the strands
    await page.click('#peek');
    assert.deepEqual(await look(), ['speak', '', 'strands']);
    await page.close();
  }
});

test('the card\'s Copy is a header icon button', async () => {
  const page = await calling();
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await voiceSays(page, { kind: 'Done' });
  await page.click('#hangup');
  const b = await page.locator('.callc .cf button.hb').boundingBox();
  assert.deepEqual([b.width, b.height], [28, 28]);
});

/* Task 21 fix round 2: the real order (the voice is ready before any words) */
test('in the real order the pen writes until the first sentence, nothing is said before its sound, and the words never jump back', async () => {
  const page = await calling({ ...LONG, pieces: [] });
  await heard(page);
  await page.waitForFunction(() => window.__ch.ask && window.__ch.voice);
  await voiceSays(page, { kind: 'Speaking', own: false });
  assert.equal(await callState(page), 'Thinking', 'the voice is ready, nothing plays yet');
  await page.evaluate(() => window.__ch.ask.onmessage({ kind: 'Words', text: 'One line from the house ' }));
  assert.equal(await page.locator('.tape .ln:not(.you) .pen #live').count(), 1, 'the pen writes while the answer is written');
  assert.equal(await page.getAttribute('.card', 'data-live'), 'think');
  await page.evaluate(() => { window.__ch.ask.onmessage({ kind: 'Words', text: 'is usually sixteen amps.' }); window.__ch.ask.onmessage({ kind: 'Done' }); });
  await voiceSays(page, SAYS);
  assert.equal(await page.locator('.tape .pen').count(), 0, 'the pen turned into words');
  assert.equal(await them(page).locator('.up').innerText(), 'One line from the house is usually sixteen amps.', 'all faint: nothing said yet');
  assert.equal(await page.getAttribute('.card', 'data-live'), null, 'nobody talks: the band is flat');
  const seen = [];
  const look = async () => seen.push(await them(page).locator('p').evaluate(p => p.querySelector('.up')?.textContent ?? ''));
  await voiceSays(page, { kind: 'Level', level: 0.4 });
  assert.equal(await callState(page), 'Speaking', 'speaking from the first sound');
  await look();
  for (const n of [1, 2, 3]) { await voiceSays(page, { kind: 'Spoken', words: n }); await look(); }
  for (let i = 1; i < seen.length; i++) assert.ok(seen[i].length <= seen[i - 1].length, `never back: ${JSON.stringify(seen)}`);
  assert.equal(await them(page).locator('.w').innerText(), 'from');
});

test('cut before the first sentence: nothing was said, so nothing said is kept', async () => {
  const page = await calling({ ...LONG, pieces: [] });
  await heard(page);
  await page.waitForFunction(() => window.__ch.ask && window.__ch.voice);
  await voiceSays(page, { kind: 'Speaking', own: false });
  await page.evaluate(() => { window.__ch.ask.onmessage({ kind: 'Words', text: 'One line from the house.' }); window.__ch.ask.onmessage({ kind: 'Done' }); });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'record').length === 2);
  await page.click('#hangup');
  const [[, kept]] = await calls(page, 'keep_call_sheet');
  assert.deepEqual(kept.call.turns[1], { ...kept.call.turns[1], who: 'them', text: 'One line from the house.', said: '' });
  assert.equal(await page.locator('.callc .ln:not(.you) .cutat').count(), 1, 'the card shows the cut at the start');
  assert.equal(await page.locator('.callc .ln:not(.you) .cut').innerText(), 'One line from the house.');
  await page.evaluate(() => window.__ch.record.onmessage({ kind: 'Failed', text: 'Stopped.' }));
  await page.fill('#q', 'Go on');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'ask').length === 2);
  assert.deepEqual((await asks(page))[1][1].messages[1], ['assistant', '…']);
});

test('the card ghost of a cut answer written with marks is the unsaid sentences as the tape showed them', async () => {
  const page = await calling({ ...TOOLED, pieces: [...words('1. **Paris** is big.\n2. Rome too.'), { kind: 'Done' }] });
  await heard(page);
  await page.waitForSelector('.card[data-state="answered"]');
  await speaks(page);
  for (const text of ['Paris is big.', 'Rome too.']) await voiceSays(page, { kind: 'Sentence', text });
  await voiceSays(page, { kind: 'Spoken', words: 2 });
  await page.click('#hangup');
  assert.equal(await page.locator('.callc .ln:not(.you) p').evaluate(p => p.firstChild.textContent), 'Paris is');
  assert.equal(await page.locator('.callc .ln:not(.you) .cutat').count(), 1);
  assert.equal(await page.locator('.callc .ln:not(.you) .cut').innerText(), 'big. Rome too.');
});

/* Task 13 (tools): Use this computer in the panel: the private desk's tray */
const HELP = 'Wilco acts only inside the private desk. It asks before every click and key.';
const SEEN = PIC;   // the tray's picture: any PNG data URL
const pcTray = page => page.locator('.tray .pc');

test('monitor_icon_hidden_when_computer_does_not_work_and_slash_list_says_why', async () => {
  const off = { ...PC, works: false, who: null, why: 'Needs a model that sees and uses tools', fix: 'add_model' };
  const page = await open({ ...WORK, replies: { ...WORK.replies, tools_available: [...DOCS.tools_available, off] } });
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'tools_available'));
  await page.waitForSelector('#docs:not([hidden])');
  assert.ok(await page.locator('#pc').isHidden(), 'no monitor icon');
  await page.fill('#q', '/pc');
  const row = page.locator('#tools .mi', { hasText: 'Use this computer' });
  await row.waitFor();
  assert.equal(await row.locator('.n span').innerText(), 'Needs a model that sees and uses tools');
  assert.equal(await row.locator('.mend').innerText(), 'Add a model');
  await page.screenshot({ path: `${SHOTS}/dropdown-pc-off.png` });
  await page.press('#q', 'Enter');
  assert.deepEqual((await calls(page, 'open_sheets')).map(c => c[1]), [{ view: 'models/add' }]);
  assert.equal(await page.locator('.tray .pc').count(), 0, 'no tray opens');
  // other reasons have no fix: the row says why and does nothing
  await page.evaluate(t => { window.__replies = { tools_available: t }; }, [{ ...off, why: 'Needs sway, grim and wtype', fix: null }]);
  await page.click('#fresh');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'tools_available').length > 1);
  await page.fill('#q', '/pc');
  await row.waitFor();
  assert.equal(await row.locator('.n span').innerText(), 'Needs sway, grim and wtype');
  assert.equal(await row.locator('.mend').count(), 0);
  assert.equal(await row.getAttribute('aria-disabled'), 'true');
});

test('tray_starts_the_desk', async () => {
  const page = await open(WORK);
  await page.waitForSelector('#pc:not([hidden])');
  assert.equal(await page.locator('#pc').getAttribute('aria-label'), 'Use this computer');
  // "/pc" and Enter open the tray, as the icon does
  await page.fill('#q', '/pc');
  const row = page.locator('#tools .mi', { hasText: 'Use this computer' });
  assert.equal(await row.locator('.n span').innerText(), 'Looks, asks before it acts');
  assert.equal(await row.locator('kbd').innerText(), '/pc');
  await page.press('#q', 'Enter');
  await pcTray(page).waitFor();
  assert.equal(await page.locator('.tray .th .name').innerText(), 'Private desk');
  assert.equal(await pcTray(page).locator('.help').innerText(), HELP);
  assert.equal(await page.locator('.foot .ready .line').innerText(), 'Qwen3.6 looks at the private desk', 'the footer names who looks');
  const desk = pcTray(page).locator('button.desk');
  assert.equal(await desk.innerText(), 'Start the private desk');
  assert.equal(await pcTray(page).locator('button.stop:visible').count(), 0, 'no Stop without a job');
  await page.screenshot({ path: `${SHOTS}/dropdown-pc-tray.png` });
  await desk.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'start_desk'));
  await page.waitForFunction(() => document.querySelector('.tray button.desk').textContent === 'Stop it');
  await desk.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'stop_desk'));
  await page.waitForFunction(() => document.querySelector('.tray button.desk').textContent === 'Start the private desk');
  // a desk that did not come up says why, and can be tried again
  await page.evaluate(() => { window.__replies = { start_desk: { error: 'The private desk did not come up in time. Try again.' } }; });
  await desk.click();
  await page.waitForFunction(() => /did not come up in time/.test(document.querySelector('.foot').innerText));
  assert.equal(await desk.innerText(), 'Start the private desk');
  // Enter with the tray open runs the job on the desk
  await page.fill('#q', 'Open the newest PDF');
  await page.press('#q', 'Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'work'));
  const [[, args]] = await calls(page, 'work');
  assert.equal(args.kind, 'computer');
  assert.deepEqual(args.messages, [['user', 'Open the newest PDF']]);
  assert.ok(await pcTray(page).isVisible(), 'the tray stays while it works');
});

test('approval_card_shows_the_crop_and_the_text_to_type', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, desk_up: true, desk_seen: SEEN } });
  await startJob(page, 'computer', 'Write to Linia');
  await piece(page, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking F4', done_text: 'Clicked F4' },
    { kind: 'Approve', id: 'step1', what: 'Click F4 in Mail', picture: PIC });
  const ask = jobTrail(page).locator('.approve');
  await ask.waitFor();
  assert.equal(await ask.locator('img').getAttribute('src'), PIC, 'the crop with the cell');
  // the tray shows the screen as the model saw it, with the planned cell, small; a tap enlarges it
  const seen = pcTray(page).locator('img.seen');
  await page.waitForFunction(s => document.querySelector('.tray img.seen')?.src === s, SEEN);
  const small = (await seen.boundingBox()).width;
  await seen.click();
  assert.ok((await seen.boundingBox()).width > small, 'enlarged');
  await seen.click();
  assert.equal((await seen.boundingBox()).width, small);
  await page.waitForTimeout(600);
  await ask.locator('button', { hasText: 'Do it' }).click();
  await piece(page, { kind: 'StepDone', id: 'step1' }, { kind: 'Step', id: 'step2', tool: 'monitor', text: 'Typing', done_text: 'Typed' },
    { kind: 'Approve', id: 'step2', what: 'Type into Mail', typed: 'Dear Linia,\nthe lease ends in March.' });
  const typed = jobTrail(page).locator('.st:last-child .approve .typed');
  await typed.waitFor();
  assert.equal(await typed.textContent(), 'Dear Linia,\nthe lease ends in March.');
  await page.screenshot({ path: `${SHOTS}/dropdown-pc-approval.png` });
  // anything but a PNG data URL is never shown
  await page.evaluate(() => { window.__replies = { desk_seen: 'https://linia.ro/x.png' }; });
  await piece(page, { kind: 'StepDone', id: 'step2' }, { kind: 'Step', id: 'step3', tool: 'eye', text: 'Looking at the private desk', done_text: 'Looked at the screen' }, { kind: 'StepDone', id: 'step3' });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'desk_seen').length >= 3);
  await page.waitForTimeout(100);
  assert.ok(await seen.isHidden());
});

test('looking_is_red_while_it_runs', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, desk_up: true, desk_seen: SEEN } });
  await startJob(page, 'computer', 'Send it');
  const looking = pcTray(page).locator('.looking');
  assert.ok(await looking.isHidden());
  await piece(page, { kind: 'Step', id: 'step1', tool: 'eye', text: 'Looking at the private desk', done_text: 'Looked at the screen' });
  await looking.waitFor();
  assert.equal(await looking.innerText(), 'Looking at the private desk');
  assert.equal(await looking.evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)');
  await page.screenshot({ path: `${SHOTS}/dropdown-pc-looking.png` });
  await piece(page, { kind: 'StepDone', id: 'step1' });
  await looking.waitFor({ state: 'hidden' });
  await page.waitForFunction(s => document.querySelector('.tray img.seen')?.src === s, SEEN);
  // a look that fails is not live either
  await piece(page, { kind: 'Step', id: 'step2', tool: 'eye', text: 'Looking at the private desk', done_text: 'Looked at the screen' });
  await looking.waitFor();
  await piece(page, { kind: 'StepFailed', id: 'step2', text: 'The picture of the desk could not be read.' });
  await looking.waitFor({ state: 'hidden' });
});

test('stop_in_the_tray_stops_the_job', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Send it');
  const stop = pcTray(page).locator('button.stop');
  await stop.waitFor();
  assert.equal(await stop.innerText(), 'Stop');
  await piece(page, { kind: 'Step', id: 'step1', tool: 'eye', text: 'Looking at the private desk', done_text: 'Looked at the screen' });
  await stop.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'stop'));
  await page.waitForSelector('.card[data-state="answered"]');
  assert.equal(await jobTrail(page).locator('.st.fail .t').innerText(), 'Stopped');
  assert.ok(await stop.isHidden(), 'no Stop once nothing runs');
  assert.ok(await pcTray(page).locator('.looking').isHidden());
});

test('esc_on_approval_says_no_with_the_desk_tray_open', async () => {
  const page = await open(WORK);
  await startJob(page, 'computer', 'Send it');
  await piece(page, { kind: 'Step', id: 'step2', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step2', what: 'Click Send in Firefox' });
  await jobTrail(page).locator('.approve').waitFor();
  await page.keyboard.press('Escape');
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]), [{ id: 'step2', yes: false }]);
  assert.ok(await pcTray(page).isVisible());
});

test('the computer test hook is gone', async () => {
  const page = await open(WORK);
  await page.waitForSelector('.foot .state:text("Ready")');
  assert.equal(await page.evaluate(() => typeof window.wilcoWork), 'undefined');
});

test('open an app on the desk: the person picks one from the installed apps', async () => {
  const apps = [{ id: 'atlas.desktop', name: 'Atlas' }, { id: 'linia-notes.desktop', name: '<img src=x onerror="window.__xss=1">Notes' }];
  const page = await open({ ...WORK, replies: { ...WORK.replies, desk_up: false, desk_apps: apps } });
  await page.waitForSelector('#pc:not([hidden])');
  await page.click('#pc');
  const openApp = pcTray(page).locator('button.apps');
  assert.equal(await openApp.count(), 1);
  assert.ok(await openApp.isHidden(), 'nothing to open apps on without the desk');
  await page.evaluate(() => { window.__replies = { ...window.__replies, desk_up: true }; });
  await pcTray(page).locator('button.desk').click();
  await page.waitForFunction(() => document.querySelector('.tray button.desk').textContent === 'Stop it');
  assert.equal(await openApp.innerText(), 'Open an app');
  await openApp.click();
  const list = pcTray(page).locator('.applist button');
  await list.first().waitFor();
  assert.deepEqual(await list.allInnerTexts(), ['Atlas', '<img src=x onerror="window.__xss=1">Notes'], 'names as text, never markup');
  assert.equal(await page.evaluate(() => window.__xss), undefined);
  await page.screenshot({ path: `${SHOTS}/dropdown-pc-apps.png` });
  await list.nth(1).click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'open_app'));
  assert.deepEqual((await calls(page, 'open_app')).map(c => c[1]), [{ id: 'linia-notes.desktop' }]);
  assert.ok(await pcTray(page).locator('.applist').isHidden(), 'the list closes once one is picked');
  // an app that would not start says why
  await page.evaluate(() => { window.__replies = { ...window.__replies, open_app: { error: 'Could not open atlas: No such file or directory (os error 2)' } }; });
  await openApp.click();
  await list.first().click();
  await page.waitForFunction(() => /Could not open atlas/.test(document.querySelector('.foot').innerText));
  // the desk stops: no apps to open
  await pcTray(page).locator('button.desk').click();
  assert.ok(await openApp.isHidden());
});

test('reload_with_the_desk_up_shows_stop_it', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, desk_up: true } });
  await page.waitForSelector('#pc:not([hidden])');
  await page.click('#pc');
  await page.waitForFunction(() => document.querySelector('.tray button.desk')?.textContent === 'Stop it');
  assert.ok((await calls(page, 'desk_up')).length >= 1, 'asked when the tray opens');
  // stopped from the wing's menu (wilco desk stop): the app says so, the tray asks again
  await page.evaluate(() => { window.__replies = { desk_up: false }; });
  await page.waitForFunction(() => window.__events?.desk);
  await page.evaluate(() => window.__events.desk());
  await page.waitForFunction(() => document.querySelector('.tray button.desk').textContent === 'Start the private desk');
});

test('the tray asks whether the desk is up after a job ends and after Stop', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, desk_up: true } });
  await startJob(page, 'computer', 'Send it');
  const n = (await calls(page, 'desk_up')).length;
  await piece(page, { kind: 'Words', text: 'Sent.' }, { kind: 'Done' });
  await page.waitForSelector('.card[data-state="answered"]');
  await page.waitForFunction(k => window.__calls.filter(c => c[0] === 'desk_up').length > k, n);
  const m = (await calls(page, 'desk_up')).length;
  await page.evaluate(() => { window.__replies = { desk_up: false }; });
  await startJob(page, 'computer', 'Send it again');
  await pcTray(page).locator('button.stop').click();
  await page.waitForFunction(k => window.__calls.filter(c => c[0] === 'desk_up').length > k + 1, m);
  await page.waitForFunction(() => document.querySelector('.tray button.desk').textContent === 'Start the private desk');
});

test('a picture that comes after the desk stopped is not shown', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, desk_up: true, desk_seen: SEEN } });
  await startJob(page, 'computer', 'Send it');
  await page.waitForFunction(() => document.querySelector('.tray button.desk')?.textContent === 'Stop it');
  await page.evaluate(() => { window.__hold = 'desk_seen'; });
  await piece(page, { kind: 'Step', id: 'step1', tool: 'eye', text: 'Looking at the private desk', done_text: 'Looked at the screen' }, { kind: 'StepDone', id: 'step1' });
  await page.waitForFunction(() => window.__release);
  await pcTray(page).locator('button.desk').click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'stop_desk'));
  await page.evaluate(() => { window.__hold = null; window.__release(); });
  await page.waitForTimeout(150);
  assert.ok(await pcTray(page).locator('img.seen').isHidden());
});

test('a job with no desk says so in plain words', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, work: { error: 'Start the private desk first.' } } });
  await startJob(page, 'computer', 'Send it');
  await page.waitForFunction(() => /Start the private desk first\./.test(document.querySelector('.foot').innerText));
});

test('with the desk tray open, an approval that moves under the pointer is not approved by that click', async () => {
  const page = await open({ ...WORK, replies: { ...WORK.replies, desk_up: true } });
  await startJob(page, 'computer', 'Send it');
  // steps enough that the sheet, shortened by the tray, scrolls
  const done = [...Array(8)].flatMap((_, i) => [{ kind: 'Step', id: `look${i}`, tool: 'eye', text: 'Looking at the private desk', done_text: 'Looked at the screen' }, { kind: 'StepDone', id: `look${i}` }]);
  await piece(page, ...done, { kind: 'Step', id: 'step1', tool: 'monitor', text: 'Clicking Send', done_text: 'Clicked Send' },
    { kind: 'Approve', id: 'step1', what: 'Click Send in Firefox' });
  const doIt = jobTrail(page).locator('.approve button', { hasText: 'Do it' });
  await doIt.waitFor();
  await page.waitForTimeout(700);
  const before = await doIt.boundingBox();
  // the sheet, shortened by the tray, scrolls (to follow new words): the box moves under the pointer
  const scrolled = await page.evaluate(() => { const s = document.querySelector('.sheet'); const was = s.scrollTop; s.scrollTop -= 40; return was - s.scrollTop; });
  assert.ok(scrolled > 0, 'the sheet scrolls with the tray open');
  await page.waitForTimeout(50);
  const after = await doIt.boundingBox();
  assert.notDeepEqual([after.x, after.y], [before.x, before.y], 'the box moved');
  await page.mouse.click(after.x + 10, after.y + 10);
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'approve')).length, 0, 'not the click that came as it moved');
  await page.waitForTimeout(700);
  await doIt.click();
  assert.deepEqual((await calls(page, 'approve')).map(c => c[1]), [{ id: 'step1', yes: true }]);
});
