import assert from "node:assert/strict";
import { test } from "node:test";
import { extractSymbols, readPaths, runtimeTokens, tokenize } from "../lib/rust-symbols.mjs";

const texts = (source) => tokenize(source).map(({ text }) => text);
const paths = (source) =>
  readPaths(runtimeTokens(source)).paths.map(({ segments }) => segments.join("::"));

test("literals, lifetimes and comments are told apart", () => {
  assert.deepEqual(texts(`/* a /* nested */ b */ r#type // tail`), ["r#type"]);
  assert.deepEqual(
    tokenize(`fn f<'a>(x: &'a str) { ('a', '\\'', '"', b'x', '\\u{1F600}', 'é') }`)
      .filter(({ kind }) => kind === "char" || kind === "lifetime")
      .map(({ text }) => text),
    ["'a", "'a", "'a'", "'\\''", "'\"'", "b'x'", "'\\u{1F600}'", "'é'"],
  );
  assert.deepEqual(texts(`r#"a " // b"# br"\\" c"x" "\\"}" 1..=2 1.5 x.0`), [
    `r#"a " // b"#`,
    `br"\\"`,
    `c"x"`,
    `"\\"}"`,
    "1",
    "..=",
    "2",
    "1.5",
    "x",
    ".",
    "0",
  ]);
  assert.throws(() => tokenize(`"open`), /unterminated string/);
  assert.throws(() => tokenize("/* open"), /unterminated block comment/);
});

test("formatting and comments leave a symbol's text alone, code changes do not", () => {
  const symbol = (source) => extractSymbols(source).get("f");
  const compact = symbol(
    `fn f(a: A, b: B) -> (T,) { match a { X => g(1), Y => { h(); } Z => return (1,) } b.map(|x| x + 1); if c { return } }`,
  );
  const wrapped = symbol(`
    /// Docs.
    fn f(
        a: A,
        b: B, // why
    ) -> (T,) {
        match a {
            X => {
                g(1)
            }
            Y => { h(); },
            Z => return (1,),
        }
        b.map(|x| {
            x + 1
        });
        if c {
            return;
        }
    }`);
  assert.equal(wrapped, compact);
  assert.notEqual(symbol("fn f() { (a,) }"), symbol("fn f() { (a) }"));
  assert.notEqual(symbol("fn f() { a & &b }"), symbol("fn f() { a && b }"));
  assert.notEqual(symbol("fn f() { g(); }"), symbol("fn f() { g() }"));
  assert.notEqual(symbol(`fn f() { "a  b" }`), symbol(`fn f() { "a b" }`));
});

test("items, members and only non-test code are extracted", () => {
  const symbols = extractSymbols(`
    #![allow(dead_code)]
    pub(crate) const fn first<const N: usize>() -> [u8; N] { [0; N] }
    static mut COUNT: usize = 0;
    pub const TABLE: &[S] = &[S { a: 1 }];
    type Alias<T> = Vec<T>;
    enum E { A, B }
    union U { a: u8 }
    struct Unit;
    struct S { a: u8 }
    impl<'a, T: Into<Vec<u8>>> fmt::Display for inner::S<T> where T: Copy {
        const LIMIT: usize = 1;
        async fn show(&self) { fn nested() {} }
    }
    trait Tr { fn required(&self); fn provided(&self) {} }
    unsafe extern "C" fn callback() {}
    macro_rules! m { ($x:expr) => { struct FromMacro; } }
    #[cfg(unix)] fn split() { 1 }
    #[cfg(windows)] fn split() { 2 }
    #[cfg(test)] fn helper() {}
    #[cfg(all(test, unix))] impl S { fn only_test(&self) {} }
    #[cfg(not(test))] fn real() {}
    #[cfg(any(test, feature = "x"))] fn maybe() {}
    #[cfg(test)] mod tests { struct Hidden; }
  `);
  assert.deepEqual([...symbols.keys()].sort(), [
    "Alias",
    "COUNT",
    "E",
    "S",
    "S::LIMIT",
    "S::show",
    "TABLE",
    "Tr",
    "Tr::provided",
    "Tr::required",
    "U",
    "Unit",
    "callback",
    "first",
    "maybe",
    "real",
    "split",
  ]);
  assert.match(symbols.get("split"), /1[\s\S]*2/);
});

test("paths come from use trees and expressions, not strings, comments or tests", () => {
  assert.deepEqual(
    paths(`
      use crate::{a::{self, B as C}, d::*};
      // crate::comment::x
      fn f() -> crate::e::E { std::fs::read("crate::string::x"); }
      #[cfg(test)] use crate::testing::T;
      fn g(#[cfg(test)] x: crate::testing::U, y: V) {}
      mod tests_support { use super::h::H; }
      mod inline_tests { #![cfg(test)] use std::env; }
      macro_rules! m { ($x:ident) => { use crate::$x; use std::fs::$x; }; }
    `),
    [
      "crate::a::self",
      "crate::a::B",
      "crate::d::*",
      "crate::e::E",
      "std::fs::read",
      "super::h::H",
      "std::fs",
    ],
  );
  assert.deepEqual(
    [...extractSymbols(`pub fn kept() {}\nmod t { #![cfg(test)] fn hidden() {} }\npub fn also() {}`).keys()],
    ["kept", "also"],
  );
});
