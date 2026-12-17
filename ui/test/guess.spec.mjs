// The guess (spec 5.9) and what counts as a question about the picture, by their words alone.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { guess, aboutPicture } from '../dropdown/guess.js';

test('only a question that names the picture, or how it looks, goes with the picture', () => {
  for (const q of ['What do you think about this picture?', 'What do you think about this first picture?',
    'Describe the drawing', 'Describe it', 'What colours did you use?', 'It looks a bit dark', 'What does it look like?', 'What do you see in it?'])
    assert.ok(aboutPicture(q), q);
  for (const q of ['Is it going to rain tomorrow?', 'Tell me about this', 'How do I take a good photo?', 'How do I look for a job?', 'Yeah.', 'Is that true?'])
    assert.ok(!aboutPicture(q), q);
});

test('"read it out loud please" reads the last answer, not the word please', () => {
  assert.deepEqual(guess('Read it out loud please'), { mode: 'speak', text: '' });
  assert.deepEqual(guess('Read this aloud: hello there.'), { mode: 'speak', text: 'hello there' });
});

test('draw out, draw up, draw conclusions and illustrate are not pictures', () => {
  for (const w of ['can you illustrate how TCP differs from UDP?', 'Draw conclusions from these numbers', 'sketch out a plan for my week', 'draw up a contract'])
    assert.equal(guess(w).mode, 'ask', w);
  assert.deepEqual(guess('Can you paint me a picture of a red barn?'), { mode: 'draw', text: 'a red barn' });
  assert.deepEqual(guess('sketch a cat'), { mode: 'draw', text: 'a cat' });
});

test('in Draw, only words that end in a question mark are asked', () => {
  for (const w of ['what a beautiful sunset over the sea', 'where the wild things are'])
    assert.deepEqual(guess(w, 'draw'), { mode: 'draw', text: w }, w);
  assert.equal(guess('what is in it?', 'draw').mode, 'ask');
  assert.equal(guess('Draw a cat?', 'draw').mode, 'draw');
});
