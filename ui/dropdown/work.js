// A job with tools: its steps, failures and approvals go to the trail as tiles; thoughts, words and
// the end go as an asked turn's do. Every text in a piece is untrusted: the trail shows it as text.

/** Runs job `kind` on `messages`; `goOn` runs it once more (a step limit's fix). Returns the
 *  working model's id ('' when the job could not start; `onEnd` has been told why).
 *  `onWait(true|false)`: an approval waits for the person, or no longer; `onNote(text)`: an answer was refused.
 *  `onPiece(p)`: every piece first (the desk's tray, or the computer check). */
export function runWork(kind, { invoke, Channel, trail, messages, onWords, onEnd, goOn, onWait, onNote, onPiece }) {
  const on = new Channel();
  on.onmessage = p => {
    onPiece?.(p);
    if (p.kind === 'Step') return trail.step(p.tool, { key: p.id, text: p.text, doneText: p.done_text });
    // a step that ends no longer waits, even unanswered (the panel was hidden)
    if (p.kind === 'StepDone') { onWait(false); return trail.close(p.id); }
    if (p.kind === 'StepFailed') { onWait(false); return trail.fail(p.id, p.text, p.fix === 'go_on' ? { label: 'Go on', icon: 'again', act: goOn } : null); }
    if (p.kind === 'Approve') {
      onWait(true);
      return trail.approve(p.id, p, yes => { onWait(false); invoke('approve', { id: p.id, yes }).catch(e => onNote(String(e))); });
    }
    if (p.kind === 'Thinking') return trail.think(p.text);
    if (p.kind === 'Words') return onWords(p.text);
    onEnd(p.kind === 'Failed' ? p.text : null);
  };
  return invoke('work', { kind, messages, on }).catch(e => { onEnd(String(e)); return ''; });
}
