// A job with tools: its steps, failures and approvals go to the trail as tiles; thoughts, words and
// the end go as an asked turn's do. Every text in a piece is untrusted: the trail shows it as text.

const SHOP = new Set(['CallDraft', 'Turn', 'Shop']);

/** Runs job `kind` on `messages`; `goOn` runs it once more (a step limit's fix); `goingOn`: this run
 *  is that Go on, so the backend continues the stopped job from its steps. Returns the
 *  working model's id ('' when the job could not start; `onEnd` has been told why).
 *  `onWait(true|false)`: an approval waits for the person, or no longer; `onNote(text)`: an answer was refused;
 *  `onPiece(p)`: every piece first (the desk's tray, or the computer check);
 *  `onUnsay(n)`: the model is asked again, so the newest `n` characters of words go;
 *  `onShop(p)`: the workshop's own pieces (CallDraft, Turn, Shop), which never end the job;
 *  `onRead(path)`: Read it under a step that saved a PDF, which reads it into Documents. */
export function runWork(kind, { invoke, Channel, trail, messages, onWords, onUnsay, onEnd, goOn, goingOn, onWait, onNote, onPiece, onShop, onRead, crew = () => 'Wilco' }) {
  const on = new Channel();
  let said = 0, thought = false;     // what the current model turn showed
  on.onmessage = p => {
    onPiece?.(p);
    // the workshop's pieces come mid-turn: they leave this turn's words and thinking counted
    if (SHOP.has(p.kind)) return onShop?.(p);
    if (p.kind === 'Retry') {
      if (thought) trail.unthink();
      onUnsay(said);
      said = 0; thought = false;
      return;
    }
    if (p.kind === 'Thinking') { thought = true; return trail.think(p.text); }
    if (p.kind === 'Words') { said += p.text.length; return onWords(p.text); }
    said = 0; thought = false;
    if (p.kind === 'Step') return trail.step(p.tool, { key: p.id, text: p.text, doneText: p.done_text });
    // a step that ends no longer waits, even unanswered (the panel was hidden)
    if (p.kind === 'StepDone') { onWait(false); return trail.close(p.id); }
    if (p.kind === 'ReadIt') return onRead && trail.offer(p.id, { label: 'Read it', icon: 'doc', act: () => onRead(p.path) });
    if (p.kind === 'StepFailed') { onWait(false); return trail.fail(p.id, p.text, p.fix === 'go_on' ? { label: 'Go on', icon: 'again', act: goOn } : null); }
    // answered (here or in the full app): the step runs on, its tile no longer asks
    if (p.kind === 'Answered') { onWait(false); return trail.answered(p.id); }
    if (p.kind === 'Approve') {
      onWait(true);
      return trail.approve(p.id, p, yes => { onWait(false); invoke('approve', { id: p.id, yes }).catch(e => onNote(String(e))); }, crew());
    }
    onEnd(p.kind === 'Failed' ? p.text : null);
  };
  return invoke('work', { kind, messages, goOn: !!goingOn, on }).catch(e => { onEnd(String(e)); return ''; });
}
