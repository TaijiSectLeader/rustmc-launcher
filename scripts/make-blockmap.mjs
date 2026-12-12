#!/usr/bin/env node
// 为发布目录中的每个安装包生成块级差量索引（1 MiB / 块）。
// 启动器更新时读取 <asset>.blockmap，用旧安装包命中块 + HTTP Range 下载缺失块。
import { createHash } from 'node:crypto';
import { createReadStream, readdirSync, statSync } from 'node:fs';
import { open, writeFile } from 'node:fs/promises';
import path from 'node:path';

const BLOCK_SIZE = 1024 * 1024;
const dir = process.argv[2] || 'artifacts';

function sha256File(file) {
  return new Promise((resolve, reject) => {
    const hash = createHash('sha256');
    createReadStream(file)
      .on('data', (chunk) => hash.update(chunk))
      .on('error', reject)
      .on('end', () => resolve(hash.digest('hex')));
  });
}

async function blockHashes(file, size) {
  const handle = await open(file, 'r');
  const blocks = [];
  const buffer = Buffer.allocUnsafe(BLOCK_SIZE);
  try {
    for (let offset = 0; offset < size; offset += BLOCK_SIZE) {
      const length = Math.min(BLOCK_SIZE, size - offset);
      const { bytesRead } = await handle.read(buffer, 0, length, offset);
      if (bytesRead !== length) throw new Error(`短读：${file} @ ${offset}`);
      blocks.push(createHash('sha256').update(buffer.subarray(0, length)).digest('hex'));
    }
  } finally {
    await handle.close();
  }
  return blocks;
}

let generated = 0;
for (const name of readdirSync(dir)) {
  if (name.endsWith('.blockmap')) continue;
  const file = path.join(dir, name);
  const stat = statSync(file);
  if (!stat.isFile() || stat.size < BLOCK_SIZE) continue;
  const sha256 = await sha256File(file);
  const blocks = await blockHashes(file, stat.size);
  const map = {
    format: 'mcw-blockmap',
    version: 1,
    file: name,
    size: stat.size,
    blockSize: BLOCK_SIZE,
    sha256,
    blocks,
  };
  await writeFile(`${file}.blockmap`, JSON.stringify(map));
  generated += 1;
  console.log(`blockmap: ${name} (${blocks.length} blocks, ${sha256.slice(0, 12)}…)`);
}
if (!generated) {
  console.error('没有生成任何 blockmap，请检查产物目录');
  process.exit(1);
}
