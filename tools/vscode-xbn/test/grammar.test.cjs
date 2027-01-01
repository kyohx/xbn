const assert = require('node:assert/strict');
const { before, test } = require('node:test');
const { readFile, readdir } = require('node:fs/promises');
const path = require('node:path');
const { Registry, parseRawGrammar, INITIAL } = require('vscode-textmate');
const { loadWASM, OnigScanner, OnigString } = require('vscode-oniguruma');

const extension = path.resolve(__dirname, '..');
const repository = path.resolve(extension, '../..');
let grammar;

before(async () => {
  await loadWASM(await readFile(require.resolve('vscode-oniguruma/release/onig.wasm')));
  const registry = new Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (patterns) => new OnigScanner(patterns),
      createOnigString: (text) => new OnigString(text),
    }),
    loadGrammar: async () => parseRawGrammar(
      await readFile(path.join(extension, 'syntaxes/xbn.tmLanguage.json'), 'utf8'),
      'xbn.tmLanguage.json',
    ),
  });
  grammar = await registry.loadGrammar('source.xbn');
});

function highlight(source) {
  let stack = INITIAL;
  const lines = source.split(/\r?\n/).map((line) => {
    const result = grammar.tokenizeLine(line, stack);
    assert.equal(result.stoppedEarly, false);
    stack = result.ruleStack;
    return {
      scope(needle, occurrence = 0) {
        let index = -1;
        for (let count = 0; count <= occurrence; count++) {
          index = line.indexOf(needle, index + 1);
          assert.notEqual(index, -1, `Missing ${needle} in ${line}`);
        }
        const token = result.tokens.find((token) => token.startIndex <= index && index < token.endIndex);
        return token.scopes.at(-1);
      },
    };
  });
  return { lines, stack };
}

test('all lexer keywords are highlighted, with ASCII case-sensitive boundaries', async () => {
  const lexer = await readFile(path.join(repository, 'crates/syntax/src/lexer.rs'), 'utf8');
  const keywords = [...lexer.slice(lexer.indexOf('fn keyword(')).matchAll(/"([a-z]+)" => Kind::/g)]
    .map((match) => match[1]);
  assert.ok(keywords.length > 50);
  for (const keyword of keywords) {
    const suffix = keyword === 'print' ? '()' : '';
    const { lines } = highlight(`${keyword}${suffix}\n${keyword.toUpperCase()}\n${keyword}_value`);
    assert.notEqual(lines[0].scope(keyword), 'variable.other.xbn', keyword);
    assert.equal(lines[1].scope(keyword.toUpperCase()), 'variable.other.xbn', keyword);
    assert.equal(lines[2].scope(`${keyword}_value`), 'variable.other.xbn', keyword);
  }
});

test('function, generic function, type and import declarations', () => {
  const { lines } = highlight([
    'pub func identity[T](value: T) -> T',
    'struct Box[T]',
    'enum Color',
    'pub alias Handler = func(int) -> int?',
    'import files',
    'let values: dict[str, stream[bytes]?] = {}',
  ].join('\n'));
  assert.equal(lines[0].scope('pub'), 'storage.modifier.xbn');
  assert.equal(lines[0].scope('identity'), 'entity.name.function.xbn');
  for (const [index, name] of [[1, 'Box'], [2, 'Color'], [3, 'Handler']]) {
    assert.equal(lines[index].scope(name), 'entity.name.type.xbn');
  }
  assert.equal(lines[4].scope('files'), 'entity.name.namespace.xbn');
  for (const name of ['dict', 'str', 'stream', 'bytes']) {
    assert.equal(lines[5].scope(name), 'storage.type.builtin.xbn');
  }
});

test('local imports highlight the module name after the dot', () => {
  for (const source of ['import .sample', 'import   .sample', 'import\t.sample']) {
    const { lines } = highlight(source);
    assert.equal(lines[0].scope('import'), 'keyword.control.import.xbn', source);
    assert.equal(lines[0].scope('sample'), 'entity.name.namespace.xbn', source);
  }
  for (const source of ['import string', 'import\tstring']) {
    assert.equal(highlight(source).lines[0].scope('string'), 'entity.name.namespace.xbn', source);
  }
});

test('import highlighting requires a separator and at most one dot', () => {
  for (const source of ['importsample', 'ximport.sample', 'import ..sample', 'import ...sample',
    'import.sample', 'import. sample', 'import . sample', 'import .\tsample']) {
    assert.equal(highlight(source).lines[0].scope('sample'), 'variable.other.xbn', source);
  }
  assert.equal(highlight('"import.sample"').lines[0].scope('sample'), 'string.quoted.double.xbn');
});

test('selective, wildcard and grouped imports highlight each module name', () => {
  const { lines } = highlight(`import math[sqrt, PI], .local[Cell]
import (
    string,
    http [*],
    .helpers [
        greet,
        make,
    ],
)
let ok = true`);
  for (const [line, name] of [[0, 'math'], [0, 'local'], [2, 'string'], [3, 'http'], [4, 'helpers']]) {
    assert.equal(lines[line].scope(name), 'entity.name.namespace.xbn');
  }
  for (const [line, name] of [[0, 'sqrt'], [0, 'PI'], [0, 'Cell'], [5, 'greet'], [6, 'make']]) {
    assert.equal(lines[line].scope(name), 'variable.other.xbn');
  }
  assert.equal(lines[3].scope('*'), 'keyword.operator.xbn');
  assert.equal(lines[9].scope('let'), 'storage.type.xbn');
});

test('integer division is an operator, comments do not nest', () => {
  const { lines } = highlight("let n = 8 // 2 ' comment\n/* outer /* inner\n*/ print(n)");
  assert.equal(lines[0].scope('//'), 'keyword.operator.xbn');
  assert.equal(lines[0].scope('2'), 'constant.numeric.xbn');
  assert.equal(lines[0].scope('comment'), 'comment.line.apostrophe.xbn');
  assert.equal(lines[1].scope('inner'), 'comment.block.xbn');
  assert.equal(lines[2].scope('print'), 'support.function.builtin.xbn');
});

test('decimal numbers, exponents, operators and constants', () => {
  const numbers = ['0', '42', '9223372036854775808', '3.14', '1e3', '1.5E-3', '2e+4'];
  const operators = ['+', '-', '*', '/', '//', '%', '**', '~', '&', '|', '^', '<<', '>>',
    '=', '+=', '-=', '*=', '/=', '==', '!=', '<', '<=', '>', '>=', '??', '?', '->'];
  for (const number of numbers) {
    assert.equal(highlight(number).lines[0].scope(number), 'constant.numeric.xbn');
  }
  for (const operator of operators) {
    assert.equal(highlight(operator).lines[0].scope(operator), 'keyword.operator.xbn');
  }
  for (const constant of ['true', 'false', 'null']) {
    assert.equal(highlight(constant).lines[0].scope(constant), 'constant.language.xbn');
  }
});

test('text and bytes use distinct escape rules from decode_literal', () => {
  const { lines } = highlight(String.raw`let text = "' /* // \n\r\t\"\\\u{1F600}\xFF"
let data = b"\x00\xFF\n\u{41}"`);
  assert.equal(lines[0].scope("'"), 'string.quoted.double.xbn');
  for (const escape of ['\\n', '\\r', '\\t', '\\"', '\\\\', '\\u{1F600}']) {
    assert.equal(lines[0].scope(escape), 'constant.character.escape.xbn', escape);
  }
  assert.equal(lines[0].scope('\\xFF'), 'invalid.illegal.escape.xbn');
  assert.equal(lines[1].scope('\\x00'), 'constant.character.escape.xbn');
  assert.equal(lines[1].scope('\\xFF'), 'constant.character.escape.xbn');
  assert.equal(lines[1].scope('\\u{41}'), 'invalid.illegal.escape.xbn');
});

test('triple-quoted strings preserve comments, escapes and braces as raw text', () => {
  const { lines } = highlight(String.raw`let raw = """
' /* \n {value} "quote"
""" + "done"
print(raw)`);
  for (const needle of ["'", '/*', '\\n', '{value}', 'quote']) {
    assert.equal(lines[1].scope(needle), 'string.quoted.triple.xbn', needle);
  }
  assert.equal(lines[2].scope('+'), 'keyword.operator.xbn');
  assert.equal(lines[2].scope('done'), 'string.quoted.double.xbn');
  assert.equal(lines[3].scope('print'), 'support.function.builtin.xbn');
});

test('interpolation handles escapes, nested strings, dictionaries and format specs', () => {
  const [line] = highlight(String.raw`print(f"{{literal}} \u{1F600} {len("abc")} {get({"x": 2}, "x")} {f"{3}"} {value:04d} end")`).lines;
  assert.equal(line.scope('{{'), 'constant.character.escape.xbn');
  assert.equal(line.scope('}}'), 'constant.character.escape.xbn');
  assert.equal(line.scope('literal'), 'string.interpolated.xbn');
  assert.equal(line.scope('\\u{1F600}'), 'constant.character.escape.xbn');
  assert.equal(line.scope('len'), 'support.function.builtin.xbn');
  assert.equal(line.scope('abc'), 'string.quoted.double.xbn');
  assert.equal(line.scope('get'), 'support.function.builtin.xbn');
  assert.equal(line.scope('2'), 'constant.numeric.xbn');
  assert.equal(line.scope('3'), 'constant.numeric.xbn');
  assert.equal(line.scope('04d'), 'constant.other.format.xbn');
  assert.equal(line.scope('end'), 'string.interpolated.xbn');
});

test('builtins do not override qualified calls or declarations', () => {
  const [line] = highlight('func len(value: int)').lines;
  assert.equal(line.scope('len'), 'entity.name.function.xbn');
  const [call] = highlight('len(value) string.len(value) custom(value) is_closed(value) copy(value)').lines;
  assert.equal(call.scope('len'), 'support.function.builtin.xbn');
  assert.equal(call.scope('len', 1), 'entity.name.function.xbn');
  assert.equal(call.scope('custom'), 'entity.name.function.xbn');
  assert.equal(call.scope('is_closed'), 'support.function.builtin.xbn');
  assert.equal(call.scope('copy'), 'support.function.builtin.xbn');
  const [spaced] = highlight('string . len(value) random.int(1, 6)').lines;
  assert.equal(spaced.scope('len'), 'entity.name.function.xbn');
  assert.equal(spaced.scope('int'), 'entity.name.function.xbn');
});

test('calls with explicit generic arguments highlight the function name', () => {
  for (const source of ['identity[str](value)', 'Box[int[]](items)',
    'module.apply[dict[str, func(int) -> int?]](handlers)']) {
    const [line] = highlight(source).lines;
    const name = source.slice(0, source.indexOf('[')).split('.').at(-1);
    assert.equal(line.scope(name), 'entity.name.function.xbn');
  }
});

test('unterminated single-line strings recover on the next line, including CRLF', () => {
  for (const source of ['"open', 'b"open', 'f"open', 'f"{value', '"escaped\\']) {
    const { lines } = highlight(`${source}\r\nlet ok = true`);
    assert.equal(lines[1].scope('let'), 'storage.type.xbn', source);
    assert.equal(lines[1].scope('true'), 'constant.language.xbn', source);
  }
});

test('real examples and smoke fixtures return to the root scope', async () => {
  const examples = (await readdir(path.join(repository, 'examples')))
    .filter((name) => name.endsWith('.xbn')).map((name) => `examples/${name}`);
  const fixtures = ['m7/text-bytes.xbn', 'm8/stream.xbn', 'm8/test_generics.xbn']
    .map((name) => `tests/fixtures/smoke/${name}`);
  const root = grammar.tokenizeLine('').ruleStack;
  for (const file of [...examples, ...fixtures]) {
    const source = await readFile(path.join(repository, file), 'utf8');
    const { stack } = highlight(source);
    assert.ok(stack.equals(root), `Unclosed scope in ${file}: ${stack}`);
  }
});

test('language configuration uses the compiler comment syntax and double quotes', async () => {
  const configuration = JSON.parse(await readFile(path.join(extension, 'language-configuration.json')));
  assert.equal(configuration.comments.lineComment, "'");
  assert.deepEqual(configuration.comments.blockComment, ['/*', '*/']);
  assert.ok(configuration.autoClosingPairs.every((pair) => pair.open !== "'"));
});
