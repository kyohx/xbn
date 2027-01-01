const assert = require('node:assert/strict');
const { before, test } = require('node:test');
const fs = require('node:fs/promises');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { Parser, Language, Query } = require('web-tree-sitter');
const { parse: parseToml } = require('smol-toml');

const extension = path.resolve(__dirname, '..');
const repository = path.resolve(extension, '../..');
let parser;
let highlights;
let brackets;

before(async () => {
  await Parser.init();
  const language = await Language.load(path.join(extension, 'tree-sitter-xbn/tree-sitter-xbn.wasm'));
  parser = new Parser();
  parser.setLanguage(language);
  highlights = new Query(language, await fs.readFile(path.join(extension, 'languages/xbn/highlights.scm'), 'utf8'));
  brackets = new Query(language, await fs.readFile(path.join(extension, 'languages/xbn/brackets.scm'), 'utf8'));
  new Query(language, await fs.readFile(path.join(extension, 'languages/xbn/overrides.scm'), 'utf8'));
});

function highlight(source) {
  const tree = parser.parse(source);
  assert.equal(tree.rootNode.hasError, false, tree.rootNode.toString());
  const captures = highlights.captures(tree.rootNode);
  return {
    has(text, name) {
      assert.ok(captures.some((capture) => capture.node.text === text && capture.name === name),
        `Missing @${name} on ${JSON.stringify(text)} in ${source}`);
    },
    at(needle, occurrence = 0) {
      let offset = -1;
      for (let index = 0; index <= occurrence; index++) {
        offset = source.indexOf(needle, offset + 1);
        assert.notEqual(offset, -1, needle);
      }
      return captures.filter(({ node }) => node.startIndex <= offset && offset < node.endIndex)
        .map(({ name }) => name);
    },
    tree,
  };
}

test('all compiler keywords are highlighted with case-sensitive identifier boundaries', async () => {
  const source = await fs.readFile(path.join(repository, 'crates/syntax/src/lexer.rs'), 'utf8');
  const keywords = [...source.slice(source.indexOf('fn keyword(')).matchAll(/"([a-z]+)" => Kind::/g)]
    .map((match) => match[1]);
  assert.ok(keywords.length > 50);
  for (const keyword of keywords) {
    const result = highlight(keyword);
    assert.ok(result.at(keyword).some((name) => name !== 'variable'), keyword);
    const upper = keyword.toUpperCase();
    assert.deepEqual(highlight(upper).at(upper), ['variable']);
    assert.deepEqual(highlight(`${keyword}_value`).at(`${keyword}_value`), ['variable']);
  }
});

test('declarations, imports, collection types and optional types', () => {
  const result = highlight(`pub func identity[T](value: T) -> stream[T]?
struct Box[T]
endstruct
enum Color
endenum
alias Callback = func(int) -> int
import files
import .sample
const LIMIT = 10
let items: dict[str, bytes] = {}`);
  for (const [text, name] of [['identity', 'function'], ['Box', 'type'], ['Color', 'type'],
    ['Callback', 'type'], ['files', 'type'], ['sample', 'type'], ['LIMIT', 'constant'],
    ['stream', 'type.builtin'], ['dict', 'type.builtin'], ['?', 'operator']]) {
    result.has(text, name);
  }
});

test('local import highlighting requires a gap before the dot and none after it', () => {
  for (const source of ['import .sample', 'import   .sample', 'import\t.sample',
    'import /* module */ .sample']) {
    highlight(source).has('sample', 'type');
  }
  for (const source of ['import.sample', 'import. sample', 'import . sample', 'import .\tsample']) {
    const tree = parser.parse(source);
    const captures = highlights.captures(tree.rootNode);
    assert.ok(!captures.some(({ node, name }) => node.text === 'sample' && name === 'type'), source);
  }
});

test('selective, wildcard and grouped imports highlight each module name', () => {
  const result = highlight(`import math[sqrt, PI], .local[Cell]
import (
    string,
    http [*],
    .helpers [
        greet,
        make,
    ],
)
print(math_value)`);
  for (const name of ['math', 'local', 'string', 'http', 'helpers']) result.has(name, 'type');
  for (const name of ['sqrt', 'PI', 'Cell', 'greet', 'make']) result.has(name, 'variable');
  result.has('*', 'operator');
  result.has('math_value', 'variable');
  const pairs = brackets.matches(result.tree.rootNode);
  assert.ok(pairs.length >= 6);
});

test('function calls, explicit generic arguments and qualified calls', () => {
  for (const [source, name] of [
    ['custom(value)', 'custom'], ['identity[str](text)', 'identity'],
    ['Box[dict[str, int[]]](values)', 'Box'], ['module . custom[int](42)', 'custom'],
    ['random.int(1, 6)', 'int'],
  ]) {
    highlight(source).has(name, 'function');
  }
  for (const name of ['print', 'len', 'is_closed', 'copy', 'read_line', 'intersection']) {
    highlight(`${name}(value)`).has(name, 'function');
  }
});

test('integer division, non-nesting block comments and apostrophe comments', () => {
  const result = highlight("let n = 8 // 2 ' comment\n/* outer /* inner\n*/ print(n)");
  result.has('//', 'operator');
  result.has('2', 'number');
  result.has("' comment", 'comment');
  result.has('/* outer /* inner\n*/', 'comment');
  result.has('print', 'function');
});

test('decimal numbers, exponents, operators and constants', () => {
  for (const number of ['0', '42', '9223372036854775808', '3.14', '1e3', '1.5E-3', '2e+4']) {
    highlight(number).has(number, 'number');
  }
  for (const operator of ['+', '-', '*', '/', '//', '%', '**', '~', '&', '|', '^',
    '<<', '>>', '=', '+=', '-=', '*=', '/=', '==', '!=', '<', '<=', '>', '>=',
    '??', '?', '->', 'not', 'and', 'or']) {
    highlight(operator).has(operator, 'operator');
  }
  highlight('true false null').has('true', 'boolean');
  highlight('true false null').has('false', 'boolean');
  highlight('true false null').has('null', 'constant.builtin');
});

test('normal and byte strings use distinct compiler escape rules', () => {
  const normal = highlight(String.raw`"' /* // \n\r\t\"\\\u{1F600}\xFF"`);
  for (const escape of ['\\n', '\\r', '\\t', '\\"', '\\\\', '\\u{1F600}']) {
    normal.has(escape, 'string.escape');
  }
  assert.deepEqual(normal.at("'"), ['string']);
  const normalEscapes = normal.tree.rootNode.descendantsOfType('escape_sequence').map((node) => node.text);
  assert.ok(!normalEscapes.includes('\\xFF'));
  const bytes = highlight(String.raw`b"\x00\xFF\n\u{41}"`);
  const byteEscapes = bytes.tree.rootNode.descendantsOfType('escape_sequence').map((node) => node.text);
  assert.deepEqual(byteEscapes, ['\\x00', '\\xFF', '\\n']);
});

test('raw triple-quoted strings preserve newlines, comments, quotes and escapes', () => {
  const raw = String.raw`"""
' /* \n {value} "quote" ""two""
"""`;
  const result = highlight(`${raw} + "done"\nprint(42)`);
  result.has(raw, 'string');
  assert.deepEqual(result.at('\\n'), ['string']);
  result.has('+', 'operator');
  result.has('print', 'function');
});

test('interpolation preserves expression highlighting with nested strings, braces and formats', () => {
  const result = highlight(String.raw`print(f"' /* {{literal}} \u{1F600} {len("abc")} {get({"x": 2}, "x")} {f"{3}"} {value:04d} end")`);
  result.has('{{', 'string.escape');
  result.has('}}', 'string.escape');
  result.has('\\u{1F600}', 'string.escape');
  result.has('len', 'function');
  result.has('abc', 'string');
  result.has('2', 'number');
  result.has('3', 'number');
  result.has(':04d', 'string.special');
  assert.ok(!result.at('len').includes('string'));
  assert.ok(!result.at('get').includes('string'));
});

test('bracket query captures nested pairs and interpolations', () => {
  const { tree } = highlight('print(f"{get({"x": [2]}, "x")}")');
  const matches = brackets.matches(tree.rootNode);
  assert.ok(matches.length >= 6);
  for (const match of matches) {
    assert.deepEqual(match.captures.map(({ name }) => name), ['open', 'close']);
    assert.ok(match.captures[0].node.startIndex < match.captures[1].node.startIndex);
  }
});

test('existing examples and smoke fixtures parse without errors', async () => {
  const examples = (await fs.readdir(path.join(repository, 'examples')))
    .filter((name) => name.endsWith('.xbn')).map((name) => `examples/${name}`);
  const fixtures = ['m7/text-bytes.xbn', 'm8/stream.xbn', 'm8/test_generics.xbn']
    .map((name) => `tests/fixtures/smoke/${name}`);
  for (const file of [...examples, ...fixtures]) {
    const source = await fs.readFile(path.join(repository, file), 'utf8');
    const tree = parser.parse(source);
    assert.equal(tree.rootNode.hasError, false, `${file}: ${tree.rootNode.toString()}`);
    assert.ok(highlights.captures(tree.rootNode).length > 0, file);
    tree.delete();
  }
});

test('Zed configuration recognizes .xbn and compiler comment syntax', async () => {
  const config = parseToml(await fs.readFile(path.join(extension, 'languages/xbn/config.toml'), 'utf8'));
  assert.equal(config.name, 'XBN');
  assert.equal(config.grammar, 'xbn');
  assert.deepEqual(config.path_suffixes, ['xbn']);
  assert.deepEqual(config.line_comments, ["' "]);
  assert.deepEqual(config.block_comment, ['/*', '*/']);
  assert.ok(config.brackets.every(({ start }) => start !== "'"));
});

test('manifest pins a grammar commit matching the generated parser', async () => {
  const manifest = parseToml(await fs.readFile(path.join(extension, 'extension.toml'), 'utf8'));
  assert.equal(manifest.id, 'xbn');
  assert.equal(manifest.schema_version, 1);
  assert.match(manifest.grammars.xbn.rev, /^[0-9a-f]{40}$/);
  const grammar = manifest.grammars.xbn;
  const committed = execFileSync('git', ['show', `${grammar.rev}:${grammar.path}/src/parser.c`],
    { cwd: repository, encoding: 'utf8' });
  assert.equal(committed, await fs.readFile(path.join(repository, grammar.path, 'src/parser.c'), 'utf8'));
});

test('all highlight captures are recognized by Zed themes', () => {
  // Zed's documented highlight names; module and function.builtin are not theme captures.
  const supported = new Set(['variable', 'function', 'type', 'constant', 'keyword', 'type.builtin',
    'boolean', 'constant.builtin', 'number', 'operator', 'comment', 'string', 'string.escape',
    'string.special', 'punctuation.bracket', 'punctuation.delimiter', 'punctuation.special']);
  for (const name of highlights.captureNames) assert.ok(supported.has(name), name);
});
