// Run with node --test tests/gpui/test_movie_gallery.mjs.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const page = readFileSync(new URL('../../videos/gpui/recording/gallery.html', import.meta.url), 'utf8');
const script = page.split('<script>')[1].split('</script>')[0];

function gallery(...counts) {
  const clips = counts.map(frames => ({
    dataset: {frames}, paused: true, currentTime: 0,
    play() { this.paused = false; return Promise.resolve(); },
    pause() { this.paused = true; },
  }));
  const controls = {
    input: {
      set value(v) { this.frame = Math.min(this.max, Math.max(0, Number(v))); },
      get value() { return String(this.frame); },
      get valueAsNumber() { return this.frame; },
    },
    '#rate': {value: '1'},
  };
  vm.runInNewContext(script, {document: {
    querySelectorAll: () => clips,
    querySelector: key => controls[key] ??= {},
  }});
  return {clips, controls, bar: controls.input};
}

test('review the entire longer take while holding the shorter landing', () => {
  const {clips, controls, bar} = gallery(41, 44);
  bar.value = 42;
  bar.oninput();
  assert.equal(clips[0].currentTime, 40.5 / 60);
  assert.equal(clips[1].currentTime, 42.5 / 60);
  controls['#next'].onclick();
  assert.equal(bar.valueAsNumber, 43);
  controls['#prev'].onclick();
  controls['#toggle'].onclick();
  assert.ok(clips[0].paused);
  assert.ok(!clips[1].paused);
});

test('one frame after a native pause starts at the displayed frame', () => {
  const {clips, controls} = gallery(41, 41);
  clips[1].paused = false;
  clips[1].onplay();
  clips[1].currentTime = 19.5 / 60;
  clips[1].paused = true;
  clips[1].onpause();
  controls['#next'].onclick();
  for (const clip of clips) assert.equal(clip.currentTime, 20.5 / 60);
});
