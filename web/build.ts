import {copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';

const root = import.meta.dir;
const dist = join(root, 'dist');

rmSync(dist, {recursive: true, force: true});
mkdirSync(dist, {recursive: true});

const entrypoints = [
  {src: 'src/client/main.ts', out: 'client.js'},
  {src: 'src/worker.ts', out: 'worker.js'},
  {src: 'src/worklets/audio.ts', out: 'audio.js'},
  {src: 'src/worklets/mic.ts', out: 'mic.js'},
];

for (const entry of entrypoints) {
  const result = await Bun.build({
    entrypoints: [join(root, entry.src)],
    target: 'browser',
    format: 'iife',
    minify: true,
    sourcemap: 'none',
  });
  if (!result.success) {
    for (const log of result.logs) {
      console.error(log);
    }
    throw new Error(`Failed to build ${entry.src}`);
  }
  const output = result.outputs[0];
  if (!output) {
    throw new Error(`No output produced for ${entry.src}`);
  }
  writeFileSync(join(dist, entry.out), await output.text());
}

const indexHtml = readFileSync(join(root, 'index.html'), 'utf8').replaceAll('{{title}}', 'Voxl');
writeFileSync(join(dist, 'index.html'), indexHtml);
copyFileSync(join(root, 'favicon.ico'), join(dist, 'favicon.ico'));
copyFileSync(join(root, 'inter.woff2'), join(dist, 'inter.woff2'));
