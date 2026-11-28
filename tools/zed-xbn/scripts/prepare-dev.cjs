const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { execFileSync } = require('node:child_process');
const { parse, stringify } = require('smol-toml');

const extension = path.resolve(__dirname, '..');
const repository = path.resolve(extension, '../..');
const git = (...args) => execFileSync('git', args, { cwd: repository, encoding: 'utf8' }).trim();
const grammarPath = 'tools/zed-xbn/tree-sitter-xbn';

if (git('status', '--porcelain', '--', grammarPath)) {
  throw new Error('文法の変更を生成・検証してコミットしてから npm run dev を実行してください。');
}

const manifest = parse(fs.readFileSync(path.join(extension, 'extension.toml'), 'utf8'));
manifest.grammars.xbn.repository = pathToFileURL(repository).href;
manifest.grammars.xbn.rev = git('rev-parse', 'HEAD');

const destination = path.join(extension, '.dev');
fs.mkdirSync(destination, { recursive: true });
fs.rmSync(path.join(destination, 'languages'), { recursive: true, force: true });
fs.cpSync(path.join(extension, 'languages'), path.join(destination, 'languages'), { recursive: true });
fs.writeFileSync(path.join(destination, 'extension.toml'), stringify(manifest));
console.log(`Zed の Install Dev Extension で次のフォルダーを選んでください:\n${destination}`);
