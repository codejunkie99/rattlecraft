#!/usr/bin/env python3
"""Checks the AnTT files in `verification/src` on a machine without the AnTT checker.

THIS PROGRAM IS NOT A PROOF CHECKER. Only `antt check` and `antt-core` can accept a proof.
A file that passes here can still fail there. The program finds mistakes early and gives
evidence that the statements are true. It needs only the Python standard library.

The checks
----------
1. Syntax. A parser for the part of AnTT that the repository uses: comments, imports,
   `abbrev pub`, `pub` theorems, records, `let`, `λ`, pairs and the operators. It reports
   undefined names, missing and unused imports, a wrong number of arguments, duplicate names,
   a clause without a signature, unbalanced parentheses, wrong indentation, and constructs that
   the existing files do not use.
2. Steps. The program computes the statement of each `let` step and of each lemma, and compares
   it with the statement in the file. It derives each `omega` step again with its own integer
   arithmetic, from only the facts that the step names. Products and quotients of variables
   are opaque in this arithmetic, so it is weaker than the real tactic. The program does not
   know how `grind` works. It reports a `grind` step as derived only if its own arithmetic
   finds it.
3. Numbers. The program evaluates each statement for all small numbers, for a grid of critical
   numbers (the constants of the statement, plus and minus 1), and for random large numbers
   that satisfy the hypotheses. It fails if the hypotheses cannot be satisfied.
4. Copies. A second, independent form of a statement can stand above the theorem. The program
   evaluates both forms and compares them for each sample.
5. Vectors. `verification/vectors.tsv` has values of the AnTT definitions. The Rust test
   `rust-engine/tests/verification_formulas.rs` compares them with the engine functions. The
   program fails if the file does not agree with the definitions. `verification/links.txt` names
   the definitions, the engine functions and the ranges of the arguments.

The copy of a statement
-----------------------
    --@ def tile_count(dim) = (dim + 255) / 256
    --@ forall x dim: x < dim => x / 256 < tile_count(dim)
    --@ engine rt_core::geom::tile_of_pixel, rt_core::geom::tiles_needed

`def` stands above an `abbrev`, `forall` above a theorem. A line without one of these words
continues the line before it. `;` separates hypotheses, `=>` starts the conclusion. The formulas
use the syntax of Python expressions with whole numbers. `/` rounds down. In a copy, `a - b` is
an error when `b` is larger than `a`. AnTT gives 0 in this case, and Rust stops or wraps. So a
copy must write `monus(a, b)` where the statement needs the result 0. `engine` names the public
Rust functions that must agree. Each of these functions must exist, and the Rust test must name
the theorem. A `?` before a function name means that the function is not in this source yet.
"""

from __future__ import annotations

import argparse
import ast
import itertools
import math
import random
import re
import sys
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


class ProofError(Exception):
    def __init__(self, kind: str, message: str, line: int = 0):
        super().__init__(message)
        self.kind = kind
        self.message = message
        self.line = line


# ---------------------------------------------------------------------------
# Library names
# ---------------------------------------------------------------------------

# The types of the library lemmas. The library is not available here. These types come from
# the use of each lemma in the files that `antt` accepted before. `test_library` checks with
# numbers that each of them is true.
LEMMAS = {
    "native.Nat": {
        "add-mul": "(a b c : ℕ) → (a + b) * c ≡ a * c + b * c",
        "mul-add": "(a b c : ℕ) → a * (b + c) ≡ a * b + a * c",
        "mul_comm": "(a b : ℕ) → a * b ≡ b * a",
        "suc-mul": "(a b : ℕ) → suc a * b ≡ a * b + b",
        "mul-le-mul": "{a b c d : ℕ} → a ≤ c → b ≤ d → a * b ≤ c * d",
        "mul-le-mul_right": "(k : ℕ) → {a b : ℕ} → a ≤ b → a * k ≤ b * k",
        "lt-div-mul-add": "{a b : ℕ} → 0 < b → a < a / b * b + b",
        "div-lt_iff_lt-mul": "{x y k : ℕ} → 0 < k → (x < y * k → x / k < y) × (x / k < y → x < y * k)",
        "mul-div_cancel_left": "(c : ℕ) → {b : ℕ} → 0 < b → (b * c) / b ≡ c",
    }
}
NATIVE_FUNCTIONS = {"max": 2, "min": 2, "suc": 1, "ltb": 2, "cond": 3}
OPERATORS = {
    "+": "◌+◌", "-": "◌-◌", "*": "◌*◌", "/": "◌/◌", "%": "◌%◌", "<": "◌<◌", "≤": "◌≤◌",
    "⊎": "◌⊎◌", "∙": "◌∙◌", "≡": "◌≡◌",
}
LIBRARY = {
    "Prim.Native.Nat": {"ℕ", "max", "min", "suc"} | {OPERATORS[o] for o in "+-*/%<≤"},
    "native.Bool": {"ltb"},
    "native.Nat": set(LEMMAS["native.Nat"]),
    "std.Bool": {"cond"},
    "std.Logic": {OPERATORS["⊎"]},
    "std.Path": {"ap", "refl", "sym", OPERATORS["∙"], OPERATORS["≡"]},
}
TACTICS = {"omega", "grind"}
KEYWORDS = {"let", "in", "record", "where", "pub", "abbrev", "from", "use", "mod", "Type"}
# Words that have a meaning in similar languages. The existing files do not use them as names.
RESERVED = {
    "and", "as", "axiom", "begin", "by", "case", "class", "constructor", "data", "def", "do", "elim",
    "else", "end", "enum", "eta", "exists", "extends", "field", "fn", "for", "forall", "fun", "goal",
    "hiding", "if", "import", "inductive", "infix", "infixl", "infixr", "instance", "is", "lemma",
    "macro", "match", "module", "mutual", "not", "of", "open", "opaque", "or", "postulate", "primitive",
    "private", "rec", "renaming", "return", "rewrite", "struct", "syntax", "tactic", "then", "theorem",
    "type", "unfold", "using", "variable", "with", "Set", "Prop", "Level", "λ",
}


# ---------------------------------------------------------------------------
# Tokens
# ---------------------------------------------------------------------------

NAME = r"[A-Za-z_ℕ][A-Za-z0-9_]*(?:-[A-Za-z0-9_]+)*"
TOKEN = re.compile(rf"(?P<section>◌[^\s◌]+◌)|(?P<num>\d+)|(?P<name>{NAME})|(?P<sym>[→×⊎≡≤<∙λ.,(){{}};:=+\-*/%])")
SPACED = set("→×⊎≡≤<∙=+-*/%:")


@dataclass(frozen=True)
class Token:
    kind: str
    text: str
    line: int
    col: int


def tokenize(text: str) -> tuple[list[Token], list[tuple[int, str]]]:
    """Returns the tokens and the comment lines."""
    tokens: list[Token] = []
    comments: list[tuple[int, str]] = []
    for number, line in enumerate(text.split("\n"), 1):
        if "\t" in line or "\r" in line:
            raise ProofError("layout", "use spaces and plain line ends", number)
        if line.startswith("--"):
            comments.append((number, line[2:]))
            continue
        pos = 0
        while pos < len(line):
            if line[pos] == " ":
                pos += 1
                continue
            if line.startswith("--", pos):
                raise ProofError("syntax", "a comment must be a complete line", number)
            m = TOKEN.match(line, pos)
            if not m:
                raise ProofError("syntax", f"unknown character {line[pos]!r}", number)
            kind, word = m.lastgroup or "", m.group()
            before = line[pos - 1] if pos else " "
            after = line[m.end()] if m.end() < len(line) else " "
            if kind == "num" and re.match(r"[A-Za-z_0-9]", after):
                raise ProofError("syntax", f"a name cannot start with the number {word}", number)
            if kind == "sym" and word in SPACED and (before != " " or after != " "):
                raise ProofError("syntax", f"put a space on both sides of `{word}`", number)
            if kind == "sym" and word in ",;" and (before == " " or after != " "):
                raise ProofError("syntax", f"put one space after `{word}` and no space before it", number)
            tokens.append(Token(kind, word, number, pos))
            pos = m.end()
    return tokens, comments


# ---------------------------------------------------------------------------
# Parser
# ---------------------------------------------------------------------------

# Expressions are tuples: ("num", n), ("var", name), ("app", f, args), ("bin", op, a, b),
# ("rel", op, a, b), ("trans", p, q), ("pair", items), ("proj", e, 1 or 2), ("lam", x, body),
# ("let", x, type or None, value, body), ("pi", x, type, body), ("ipi", x, type, body),
# ("arrow", a, b), ("prod", a, b), ("sum", a, b), ("record", fields), ("type", n).


class Parser:
    def __init__(self, tokens: list[Token], implicit: bool = False):
        end = tokens[-1].line if tokens else 0
        self.toks = tokens + [Token("end", "end of the declaration", end, 0)]
        self.i = 0
        self.implicit = implicit

    def peek(self, k: int = 0) -> Token:
        return self.toks[min(self.i + k, len(self.toks) - 1)]

    def at(self, *texts: str) -> bool:
        t = self.peek()
        return t.kind in ("sym", "name") and t.text in texts

    def fail(self, message: str, kind: str = "syntax"):
        raise ProofError(kind, message, self.peek().line)

    def next(self) -> Token:
        t = self.peek()
        self.i += 1
        return t

    def expect(self, text: str) -> Token:
        if not self.at(text):
            self.fail(f"expected `{text}`, found `{self.peek().text}`")
        return self.next()

    def name(self) -> str:
        t = self.peek()
        if t.kind != "name" or t.text in KEYWORDS or t.text == "ℕ":
            self.fail(f"expected a name, found `{t.text}`")
        if t.text in RESERVED or t.text in TACTICS:
            self.fail(f"`{t.text}` can be a reserved word", "name")
        return self.next().text

    def done(self) -> None:
        if self.peek().kind != "end":
            self.fail(f"unexpected `{self.peek().text}`")

    def binder_names(self) -> list[str] | None:
        """The names of a binder `(x y : T)`. None if the next tokens are not a binder."""
        if not self.at("(") and not (self.implicit and self.at("{")):
            return None
        k = 1
        while self.peek(k).kind == "name" and self.peek(k).text not in KEYWORDS:
            k += 1
        if k == 1 or self.peek(k).text != ":":
            return None
        kind = "ipi" if self.next().text == "{" else "pi"
        names = [self.name() for _ in range(k - 1)]
        if len(set(names)) != len(names):
            self.fail("a binder has the same name two times", "duplicate")
        return [kind, *names]

    def expr(self):
        if self.at("let"):
            self.next()
            x = self.name()
            ty = None
            if self.at(":"):
                self.next()
                ty = self.expr()
            self.expect("=")
            value = self.expr()
            self.expect("in")
            return ("let", x, ty, value, self.expr())
        if self.at("λ"):
            self.next()
            x = self.name()
            self.expect(".")
            return ("lam", x, self.expr())
        names = self.binder_names()
        if names:
            self.expect(":")
            ty = self.expr()
            self.expect("}" if names[0] == "ipi" else ")")
            self.expect("→")
            body = self.expr()
            for x in reversed(names[1:]):
                body = (names[0], x, ty, body)
            return body
        left = self.product()
        if self.at("→"):
            self.next()
            return ("arrow", left, self.expr())
        return left

    def product(self):
        start = self.i
        left = self.relation()
        if not self.at("×", "⊎"):
            return left
        self.parenthesized(start)
        kind = "prod" if self.next().text == "×" else "sum"
        start = self.i
        right = self.relation()
        self.parenthesized(start)
        if self.at("×", "⊎"):
            self.fail("put parentheses around a chain of `×` or `⊎`")
        return (kind, left, right)

    def parenthesized(self, start: int) -> None:
        depth = 0
        for k in range(start, self.i):
            if self.toks[k].kind == "sym":
                depth += {"(": 1, ")": -1}.get(self.toks[k].text, 0)
            if depth == 0 and k < self.i - 1:
                break
        else:
            if self.toks[start].text == "(":
                return
        self.fail("put parentheses around each side of `×` and `⊎`")

    def relation(self):
        left = self.path()
        if not self.at("≤", "<", "≡"):
            return left
        op = self.next().text
        right = self.path()
        if self.at("≤", "<", "≡"):
            self.fail("two relations need parentheses")
        return ("rel", op, left, right)

    def path(self):
        left = self.sum()
        if self.at("∙"):
            self.next()
            left = ("trans", left, self.sum())
            if self.at("∙"):
                self.fail("the existing files join only two equations with `∙`")
        return left

    def sum(self):
        left, mod = self.term()
        ops = set()
        while self.at("+", "-"):
            op = self.next().text
            right, right_mod = self.term()
            if mod or right_mod:
                self.fail("put parentheses around `%` next to `+` or `-`")
            ops.add(op)
            left = ("bin", op, left, right)
        if len(ops) > 1:
            self.fail("put parentheses in a mix of `+` and `-`")
        return left

    def term(self):
        left = self.application()
        ops = []
        while self.at("*", "/", "%"):
            op = self.next().text
            ops.append(op)
            left = ("bin", op, left, self.application())
        if "%" in ops and len(ops) > 1:
            self.fail("put parentheses around `%` next to `*` or `/`")
        return left, "%" in ops

    def starts_atom(self) -> bool:
        t = self.peek()
        return t.kind == "num" or (t.kind == "name" and t.text not in KEYWORDS) or (t.kind == "sym" and t.text == "(")

    def application(self):
        head = self.atom()
        args = []
        while self.starts_atom():
            args.append(self.atom())
        return ("app", head, tuple(args)) if args else head

    def atom(self):
        t = self.peek()
        if t.kind == "num":
            return ("num", int(self.next().text))
        if self.at("Type"):
            self.next()
            if self.peek().kind != "num":
                self.fail("expected a level after `Type`")
            return ("type", int(self.next().text))
        if self.at("record"):
            return self.record_value()
        if t.kind == "name" and t.text not in KEYWORDS:
            return ("var", self.next().text)
        if not self.at("("):
            self.fail(f"expected an expression, found `{t.text}`")
        self.next()
        items = [self.expr()]
        while self.at(","):
            self.next()
            items.append(self.expr())
        self.expect(")")
        e = items[0] if len(items) == 1 else ("pair", tuple(items))
        while self.at(".") and self.peek(1).kind == "num":
            self.next()
            part = int(self.next().text)
            if part not in (1, 2):
                self.fail("a pair has the parts .1 and .2")
            e = ("proj", e, part)
        return e

    def record_value(self):
        self.next()
        self.expect("{")
        fields = []
        while not self.at("}"):
            x = self.name()
            self.expect("=")
            fields.append((x, self.expr()))
            self.expect(";")
        self.expect("}")
        return ("record", tuple(fields))


def parse_type(text: str):
    """Parses the type of a library lemma. Only these types have implicit binders."""
    tokens, _ = tokenize(text)
    p = Parser(tokens, implicit=True)
    t = p.expr()
    p.done()
    return t


# ---------------------------------------------------------------------------
# Modules
# ---------------------------------------------------------------------------


@dataclass
class Decl:
    kind: str  # "abbrev", "theorem", "record" or "value"
    name: str
    line: int
    type: tuple
    params: list[str] = field(default_factory=list)
    body: tuple | None = None
    notes: list[tuple[int, str]] = field(default_factory=list)


@dataclass
class Import:
    module: str
    names: list[str]
    public: bool
    line: int


class Module:
    """One parsed file. `errors` has the syntax errors."""

    def __init__(self, name: str, text: str):
        self.name = name
        self.text = text
        self.imports: list[Import] = []
        self.submodules: list[tuple[str, int]] = []
        self.decls: list[Decl] = []
        self.errors: list[ProofError] = []
        self.has_copies = False
        try:
            self.tokens, self.comments = tokenize(text)
            groups = self.split()
        except ProofError as e:
            self.errors.append(e)
            return
        if not text.startswith("--"):
            self.errors.append(ProofError("layout", "a file starts with a comment that names its content", 1))
        notes = [(n, c[1:]) for n, c in self.comments if c.startswith("@")]
        self.has_copies = bool(notes)
        signature: Decl | None = None
        for group in groups:
            try:
                own = [x for x in notes if x[0] < group[0].line]
                notes = notes[len(own):]
                signature = self.declaration(group, signature, own)
            except ProofError as e:
                self.errors.append(e)
                signature = None
        if signature:
            self.errors.append(ProofError("syntax", f"`{signature.name}` has a type but no definition", signature.line))
        if notes:
            self.errors.append(ProofError("copy", "a `--@` comment has no declaration below it", notes[0][0]))

    def split(self) -> list[list[Token]]:
        """Splits the file at the tokens in column 0. A continuation line starts with spaces."""
        groups: list[list[Token]] = []
        stack: list[Token] = []
        comment_lines = {n for n, _ in self.comments}
        last_line = 0
        for t in self.tokens:
            starts = t.col == 0 and not (stack and stack[-1].text == "{")
            if starts:
                if stack:
                    raise ProofError("syntax", f"`{stack[-1].text}` has no closing parenthesis", stack[-1].line)
                groups.append([])
            elif not groups:
                raise ProofError("layout", "the first declaration must start in column 0", t.line)
            elif t.line != last_line:
                if t.col == 1 or t.col % 2 and t.col > 0:
                    raise ProofError("layout", "indent with an even number of spaces", t.line)
                if any(n in comment_lines for n in range(last_line + 1, t.line)):
                    raise ProofError("layout", "a comment stands inside a declaration", t.line)
            if t.kind == "sym" and t.text in "({":
                stack.append(t)
            if t.kind == "sym" and t.text in ")}":
                if not stack or {"(": ")", "{": "}"}[stack[-1].text] != t.text:
                    raise ProofError("syntax", f"`{t.text}` has no opening parenthesis", t.line)
                stack.pop()
            groups[-1].append(t)
            last_line = t.line
        if stack:
            raise ProofError("syntax", f"`{stack[-1].text}` has no closing parenthesis", stack[-1].line)
        return groups

    def declaration(self, group: list[Token], signature: Decl | None, notes) -> Decl | None:
        p = Parser(group)
        line = group[0].line
        first = p.peek().text
        second = p.peek(1).text
        if signature:
            if p.name() != signature.name:
                raise ProofError("name", f"expected the definition of `{signature.name}`, found `{first}`", line)
            while p.peek().kind == "name" and p.peek().text not in KEYWORDS:
                signature.params.append(p.name())
            p.expect("=")
            signature.body = p.expr()
            p.done()
            if len(set(signature.params)) != len(signature.params):
                raise ProofError("duplicate", f"`{first}` has the same argument name two times", line)
            self.decls.append(signature)
            return None
        if first == "pub" and second == "mod":
            p.next(), p.next()
            self.submodules.append((p.name(), line))
            p.done()
            return None
        if first == "from" or (first == "pub" and second == "from"):
            if self.decls:
                raise ProofError("layout", "imports stand before the first declaration", line)
            self.imports.append(self.import_line(p, first == "pub", line))
            return None
        if first == "pub" and second == "record":
            p.next(), p.next()
            name = p.name()
            p.expect(":")
            if p.atom() != ("type", 0):
                raise ProofError("syntax", "a record has the type `Type 0`", line)
            p.expect("where")
            fields = []
            while p.at("pub"):
                p.next()
                x = p.name()
                p.expect(":")
                fields.append((x, p.expr()))
            p.done()
            self.decls.append(Decl("record", name, line, ("type", 0), [], tuple(fields), notes))
            return None
        if first == "abbrev":
            p.next()
            p.expect("pub")
            kind = "abbrev"
        elif first == "pub":
            p.next()
            kind = "theorem"
        else:
            raise ProofError("syntax", f"`{first}` has no type above it", line)
        name = p.name()
        p.expect(":")
        ty = p.expr()
        p.done()
        return Decl(kind, name, line, ty, notes=notes)

    @staticmethod
    def import_line(p: Parser, public: bool, line: int) -> Import:
        if public:
            p.next()
        p.expect("from")
        path = [p.name()]
        while p.at("."):
            p.next()
            path.append(p.name())
        p.expect("use")
        names = []
        while True:
            t = p.next()
            if t.kind not in ("name", "section") or t.text in KEYWORDS:
                raise ProofError("syntax", f"expected a name in the import list, found `{t.text}`", t.line)
            names.append(t.text)
            if not p.at(","):
                break
            p.next()
        p.done()
        return Import(".".join(path), names, public, line)


@dataclass
class Global:
    """A name that a module can use."""

    kind: str  # "nat", "native", "lemma", "path", "operator", "abbrev", "theorem", "record", "value"
    name: str
    module: str
    decl: Decl | None = None
    type: tuple | None = None
    function: object = None  # the Python function of an abbreviation
    copy: object = None  # the Python function of the copy of an abbreviation

    @property
    def arity(self) -> int:
        return NATIVE_FUNCTIONS[self.name] if self.kind == "native" else len(self.decl.params)


def library_global(module: str, name: str) -> Global:
    if name == "ℕ":
        return Global("nat", name, module)
    if name in NATIVE_FUNCTIONS:
        return Global("native", name, module)
    if name.startswith("◌"):
        return Global("operator", name, module)
    if name in ("sym", "ap", "refl"):
        return Global("path", name, module)
    return Global("lemma", name, module, type=parse_type(LEMMAS[module][name]))


# ---------------------------------------------------------------------------
# Normal forms
# ---------------------------------------------------------------------------

# A number in normal form: ("num", n), ("var", id), ("meta", id), ("bin", op, a, b),
# ("app", function, args) for min, max, suc, ltb, cond.
# A statement in normal form: ("le", a, b), ("eq", a, b), ("prod", A, B), ("sum", A, B),
# ("arrow", A, B), ("pi", id, B), ("ipi", id, B), ("recty", name). `a < b` is `suc a ≤ b`.


def fold(t):
    """Computes an operation on two literals. Nothing else changes."""
    if t[0] == "bin" and t[2][0] == "num" and t[3][0] == "num":
        op, a, b = t[1], t[2][1], t[3][1]
        if op == "+":
            return ("num", a + b)
        if op == "-":
            return ("num", max(a - b, 0))
        if op == "*":
            return ("num", a * b)
        if b:
            return ("num", a // b if op == "/" else a % b)
    if t[0] == "app" and all(x[0] == "num" for x in t[2]):
        if t[1] == "suc":
            return ("num", t[2][0][1] + 1)
        if t[1] in ("min", "max"):
            return ("num", (min if t[1] == "min" else max)(t[2][0][1], t[2][1][1]))
    return t


def replace(t, f):
    """Rebuilds a normal form with `f` applied to each variable and unknown."""
    k = t[0]
    if k in ("var", "meta"):
        return f(t)
    if k in ("num", "recty"):
        return t
    if k == "bin":
        return fold(("bin", t[1], replace(t[2], f), replace(t[3], f)))
    if k == "app":
        return fold(("app", t[1], tuple(replace(x, f) for x in t[2])))
    if k in ("pi", "ipi"):
        return (k, t[1], replace(t[2], f))
    return (k, replace(t[1], f), replace(t[2], f))


def canonical(t, names=None, depth=0):
    """Names bound variables by position, so that equal statements are equal tuples."""
    names = names or {}
    if t[0] in ("pi", "ipi"):
        return (t[0], canonical(t[2], {**names, t[1]: ("bound", depth)}, depth + 1))
    if t[0] == "var":
        return names.get(t[1], t)
    if t[0] == "app":
        return ("app", t[1], tuple(canonical(x, names, depth) for x in t[2]))
    if t[0] in ("num", "recty", "meta"):
        return t
    return tuple(canonical(x, names, depth) if isinstance(x, tuple) else x for x in t)


def has_unknown(t) -> bool:
    return isinstance(t, tuple) and (t[0] == "meta" or any(has_unknown(x) for x in t))


def show(t) -> str:
    """A readable form for messages."""
    k = t[0]
    if k == "num":
        return str(t[1])
    if k == "var":
        return t[1].split("#")[0]
    if k == "meta":
        return "?"
    if k == "bin":
        return f"({show(t[2])} {t[1]} {show(t[3])})"
    if k == "app":
        return "(" + " ".join([t[1], *map(show, t[2])]) + ")"
    if k == "le":
        if t[1][0] == "app" and t[1][1] == "suc":
            return f"{show(t[1][2][0])} < {show(t[2])}"
        return f"{show(t[1])} ≤ {show(t[2])}"
    if k == "eq":
        return f"{show(t[1])} ≡ {show(t[2])}"
    if k in ("pi", "ipi"):
        return f"({t[1].split('#')[0]} : ℕ) → {show(t[2])}"
    if k == "recty":
        return t[1]
    return f"({show(t[1])}) {dict(prod='×', sum='⊎', arrow='→')[k]} ({show(t[2])})"


# ---------------------------------------------------------------------------
# Integer arithmetic for `omega`
# ---------------------------------------------------------------------------


class Arithmetic:
    """Shows that facts imply a goal in linear integer arithmetic.

    The method is Fourier-Motzkin elimination with exact handling of equations and rounding of
    the constants. It is sound: it never accepts a wrong conclusion. It is not complete.
    `extended` adds the distributive law, commutative products, the range of `a % b`, and
    `cond`. The program uses it only to describe steps that need more than the basic rules.
    """

    LIMIT = 1500

    def __init__(self, extended: bool = False):
        self.extended = extended
        self.index: dict = {}
        self.facts: list = []  # ("ge" or "eq", {atom: coefficient}, constant)
        self.cases: list = []  # pairs of fact lists; one of the two is true
        self.memo: dict = {}

    @staticmethod
    def add(a, b, k=1):
        out = dict(a[0])
        for x, c in b[0].items():
            out[x] = out.get(x, 0) + k * c
            if out[x] == 0:
                del out[x]
        return (out, a[1] + k * b[1])

    @staticmethod
    def scale(a, k):
        return ({x: c * k for x, c in a[0].items()}, a[1] * k) if k else ({}, 0)

    def atom(self, key):
        i = self.index.setdefault(key, len(self.index))
        v = ({i: 1}, 0)
        self.facts.append(("ge", *v))
        return v

    def ge(self, a, b, minus=0):
        """The fact a ≥ b + minus."""
        d, c = self.add(a, b, -1)
        return ("ge", d, c - minus)

    def eq(self, a, b):
        return ("eq", *self.add(a, b, -1))

    def number(self, t):
        if t not in self.memo:
            self.memo[t] = self.compute(t)
        return self.memo[t]

    def compute(self, t):
        k = t[0]
        if k == "num":
            return ({}, t[1])
        if k == "var":
            return self.atom(t)
        if k == "app":
            return self.function(t)
        op = t[1]
        a, b = self.number(t[2]), self.number(t[3])
        if op == "+":
            return self.add(a, b)
        if op == "-":
            d = self.add(a, b, -1)
            if not d[0]:
                return ({}, max(d[1], 0))
            v = self.atom(t)
            zero = ({}, 0)
            self.facts += [self.ge(v, d), self.ge(a, v)]
            self.cases.append(([self.ge(d, zero), self.eq(v, d)], [self.ge(zero, d), self.eq(v, zero)]))
            return v
        if op == "*":
            if not a[0]:
                return self.scale(b, a[1])
            if not b[0]:
                return self.scale(a, b[1])
            return self.product(a, b) if self.extended else self.atom(t)
        # `/` and `%`
        if b[0] or b[1] == 0:
            v = self.atom(t)
            if op == "%" and self.extended:
                self.cases.append(([self.ge(({}, 0), b)], [self.ge(b, v, 1)]))
            return v
        n = b[1]
        if not a[0]:
            return ({}, a[1] // n if op == "/" else a[1] % n)
        quotient = ("bin", "/", t[2], t[3])
        if op == "%":
            return self.add(a, self.number(quotient), -n)
        v = self.atom(t)
        self.facts += [self.ge(a, self.scale(v, n)), self.ge(self.add(self.scale(v, n), ({}, n - 1)), a)]
        return v

    def product(self, a, b):
        """The product of two sums as a sum of monomials with sorted factors."""
        keys = {i: key for key, i in self.index.items()}
        out = ({}, 0)
        left = [*a[0].items(), (None, a[1])]
        right = [*b[0].items(), (None, b[1])]
        for (x, c), (y, d) in itertools.product(left, right):
            if c * d == 0:
                continue
            factors = []
            for z in (x, y):
                if z is not None:
                    factors += keys[z][1] if keys[z][0] == "monomial" else [z]
            if not factors:
                term = ({}, 1)
            elif len(factors) == 1:
                term = ({factors[0]: 1}, 0)
            else:
                term = self.atom(("monomial", tuple(sorted(factors))))
            out = self.add(out, term, c * d)
        return out

    def function(self, t):
        name, args = t[1], t[2]
        if name == "suc":
            return self.add(self.number(args[0]), ({}, 1))
        if name == "cond" and self.extended and args[0][0] == "app":
            a, b = (self.number(x) for x in args[0][2])
            x, y = self.number(args[1]), self.number(args[2])
            v = self.atom(t)
            self.cases.append(([self.ge(b, a, 1), self.eq(v, x)], [self.ge(a, b), self.eq(v, y)]))
            return v
        if name not in ("min", "max"):
            return self.atom(t)
        a, b = self.number(args[0]), self.number(args[1])
        v = self.atom(t)
        if name == "min":
            self.facts += [self.ge(a, v), self.ge(b, v)]
            self.cases.append(([self.ge(v, a)], [self.ge(v, b)]))
        else:
            self.facts += [self.ge(v, a), self.ge(v, b)]
            self.cases.append(([self.ge(a, v)], [self.ge(b, v)]))
        return v

    def assume(self, p) -> None:
        if p[0] == "le":
            self.facts.append(self.ge(self.number(p[2]), self.number(p[1])))
        elif p[0] == "eq":
            self.facts.append(self.eq(self.number(p[1]), self.number(p[2])))
        elif p[0] == "prod":
            self.assume(p[1])
            self.assume(p[2])
        else:
            raise ProofError("step", f"`omega` gets a fact that is not arithmetic: {show(p)}")

    def negations(self, goal) -> list:
        """The negation of the goal as a list of alternatives. Each one is a list of facts."""
        if goal[0] == "le":
            return [[self.ge(self.number(goal[1]), self.number(goal[2]), 1)]]
        if goal[0] == "eq":
            a, b = self.number(goal[1]), self.number(goal[2])
            return [[self.ge(a, b, 1)], [self.ge(b, a, 1)]]
        if goal[0] == "prod":
            return self.negations(goal[1]) + self.negations(goal[2])
        if goal[0] == "sum":
            return [x + y for x in self.negations(goal[1]) for y in self.negations(goal[2])]
        raise ProofError("step", f"`omega` gets a goal that is not arithmetic: {show(goal)}")

    @classmethod
    def implies(cls, facts, goal, extended: bool = False) -> bool:
        a = cls(extended)
        for p in facts:
            a.assume(p)
        alternatives = a.negations(goal)
        return all(a.refute(a.facts + n, a.cases) for n in alternatives)

    def refute(self, facts, cases) -> bool:
        if self.impossible(facts):
            return True
        if not cases:
            return False
        (one, two), rest = cases[0], cases[1:]
        return self.refute(facts + one, rest) and self.refute(facts + two, rest)

    def impossible(self, facts) -> bool:
        """True if no whole numbers satisfy all facts."""
        fresh = -1
        equations = [(dict(d), c) for kind, d, c in facts if kind == "eq"]
        ranges = [(dict(d), c) for kind, d, c in facts if kind == "ge"]
        while True:
            while equations:
                d, c = equations.pop()
                if not d:
                    if c:
                        return True
                    continue
                g = math.gcd(*d.values())
                if c % g:
                    return True
                d, c = {x: v // g for x, v in d.items()}, c // g
                x = min(d, key=lambda y: (abs(d[y]), str(y)))
                if abs(d[x]) > 1:
                    # No unit coefficient: introduce a new variable, as in the omega test.
                    m = abs(d[x]) + 1

                    def near(v):
                        return v - m * ((2 * v + m) // (2 * m))

                    equations.append((d, c))
                    d, c = {y: near(v) for y, v in d.items() if near(v)}, near(c)
                    d[fresh] = -m
                    fresh -= 1
                sign = d.pop(x)
                value = ({y: -v * sign for y, v in d.items()}, -c * sign)

                def put(form):
                    k = form[0].get(x, 0)
                    if not k:
                        return form
                    return self.add(({y: v for y, v in form[0].items() if y != x}, form[1]), value, k)

                equations = [put(f) for f in equations]
                ranges = [put(f) for f in ranges]
            # Divide each range by the common factor and keep the strongest constant.
            best: dict = {}
            for d, c in ranges:
                if not d:
                    if c < 0:
                        return True
                    continue
                g = math.gcd(*d.values())
                key = tuple(sorted((x, v // g) for x, v in d.items()))
                best[key] = min(best.get(key, c // g), c // g)
            ranges = []
            for key, c in best.items():
                other = best.get(tuple((x, -v) for x, v in key))
                if other is not None and c + other < 0:
                    return True
                if other is not None and c + other == 0:
                    if key[0][1] > 0:
                        equations.append((dict(key), c))
                else:
                    ranges.append((dict(key), c))
            if equations:
                continue
            if not ranges:
                return False
            if len(ranges) > self.LIMIT:
                return False
            # Eliminate the variable with the fewest new facts. Prefer an exact elimination.
            count: dict = {}
            for d, _ in ranges:
                for x, v in d.items():
                    low, high, unit = count.get(x, (0, 0, True))
                    count[x] = (low + (v > 0), high + (v < 0), unit and abs(v) == 1)
            x = min(count, key=lambda y: (count[y][0] * count[y][1] - sum(count[y][:2]), not count[y][2], str(y)))
            low = [f for f in ranges if f[0].get(x, 0) > 0]
            high = [f for f in ranges if f[0].get(x, 0) < 0]
            ranges = [f for f in ranges if x not in f[0]]
            for (d, c), (e, f) in itertools.product(low, high):
                ranges.append(self.add(self.scale((d, c), -e[x]), (e, f), d[x]))


# ---------------------------------------------------------------------------
# Declarations and proof steps
# ---------------------------------------------------------------------------


class Env:
    """Local names: numbers with their normal form, and proofs with their statement."""

    def __init__(self, numbers=None, proofs=None):
        self.numbers = dict(numbers or {})
        self.proofs = dict(proofs or {})

    def number(self, name, value) -> "Env":
        proofs = {k: v for k, v in self.proofs.items() if k != name}
        return Env({**self.numbers, name: value}, proofs)

    def proof(self, name, statement) -> "Env":
        numbers = {k: v for k, v in self.numbers.items() if k != name}
        return Env(numbers, {**self.proofs, name: statement})


class ModuleChecker:
    """Checks the names, the types and the proof steps of one module."""

    def __init__(self, module: Module, project: "Project"):
        self.module = module
        self.project = project
        self.scope: dict[str, Global] = {}
        self.used: set[str] = set()
        self.exports: dict[str, Global] = {}
        self.errors: list[ProofError] = list(module.errors)
        self.steps: Counter = Counter()
        self.weak_steps: list[str] = []  # steps that need more than the basic rules
        self.open_steps: list[str] = []  # `grind` steps that the program does not derive
        self.uses: dict[str, set[str]] = {}  # theorem -> theorems that its proof uses
        self.fresh = itertools.count(1)
        self.current = ""

    # ----- names -----

    def error(self, kind: str, message: str, line: int) -> None:
        self.errors.append(ProofError(kind, message, line))

    def run(self) -> None:
        for imp in self.module.imports:
            self.add_import(imp)
        for decl in self.module.decls:
            self.current = decl.name
            if decl.name in self.scope:
                self.error("duplicate", f"`{decl.name}` is defined two times", decl.line)
                continue
            try:
                self.check_decl(decl)
            except ProofError as e:
                self.error(e.kind, f"{decl.name}: {e.message}", e.line or decl.line)
        for imp in self.module.imports:
            for n in imp.names:
                if not imp.public and n in self.scope and n not in self.used and not self.module.errors:
                    self.error("import", f"the import `{n}` is not used", imp.line)

    def add_import(self, imp: Import) -> None:
        if imp.names != sorted(imp.names):
            self.error("import", f"the names from {imp.module} are not in sorted order", imp.line)
        if imp.module in LIBRARY:
            known = {n: library_global(imp.module, n) for n in imp.names if n in LIBRARY[imp.module]}
            hint = " in the names that the existing files use"
        else:
            prefix, _, name = imp.module.partition(".")
            other = self.project.checked(name) if prefix == self.project.name else None
            if other is None:
                self.error("import", f"the module {imp.module} does not exist", imp.line)
                return
            known, hint = other.exports, ""
        for n in imp.names:
            if n not in known:
                self.error("import", f"{imp.module} has no `{n}`{hint}", imp.line)
            elif n in self.scope:
                self.error("duplicate", f"the import `{n}` is defined two times", imp.line)
            else:
                self.scope[n] = known[n]
                if imp.public:
                    self.exports[n] = known[n]

    def lookup(self, name: str) -> Global:
        g = self.scope.get(name)
        if g is None:
            raise ProofError("name", f"`{name}` is not defined here")
        self.used.add(name)
        if g.kind in ("theorem", "value") and self.current:
            self.uses.setdefault(self.current, set()).add(g.name)
        return g

    def operator(self, symbol: str) -> None:
        name = OPERATORS[symbol]
        if name not in self.scope:
            raise ProofError("import", f"the operator `{symbol}` needs the import `{name}`")
        self.used.add(name)

    # ----- normal forms -----

    def variable(self, name: str):
        return ("var", f"{name}#{next(self.fresh)}")

    def nat(self, e, env: Env):
        k = e[0]
        if k == "num":
            return e
        if k == "var":
            if e[1] in env.numbers:
                return env.numbers[e[1]]
            if e[1] in env.proofs:
                raise ProofError("type", f"`{e[1]}` is a proof, not a number")
            return self.call(e[1], (), env)
        if k == "app":
            if e[1][0] != "var" or e[1][1] in env.numbers:
                raise ProofError("type", "only a named function can have arguments")
            return self.call(e[1][1], e[2], env)
        if k == "bin":
            self.operator(e[1])
            return fold(("bin", e[1], self.nat(e[2], env), self.nat(e[3], env)))
        if k == "let":
            if e[2] is not None:
                raise ProofError("type", "a `let` for a number has no type in the existing files")
            return self.nat(e[4], env.number(e[1], self.nat(e[3], env)))
        raise ProofError("type", "expected a number")

    def call(self, name: str, args, env: Env):
        if name in TACTICS:
            raise ProofError("type", f"`{name}` is not a number")
        g = self.lookup(name)
        if g.kind not in ("abbrev", "native"):
            raise ProofError("type", f"`{name}` is not a number")
        if len(args) != g.arity:
            raise ProofError("arity", f"`{name}` needs {g.arity} arguments and has {len(args)}")
        if g.kind == "native":
            if name == "cond":
                test = args[0]
                if test[0] != "app" or test[1] != ("var", "ltb"):
                    raise ProofError("type", "`cond` needs a test with `ltb`")
                values = (self.call("ltb", test[2], env), *(self.nat(a, env) for a in args[1:]))
                return ("app", name, values)
            return fold(("app", name, tuple(self.nat(a, env) for a in args)))
        values = [self.nat(a, env) for a in args]
        owner = self.project.checked(g.module) if g.module != self.module.name else self
        return owner.nat(g.decl.body, Env(dict(zip(g.decl.params, values))))

    def statement(self, t, env: Env):
        k = t[0]
        if k in ("pi", "ipi"):
            if t[2] != ("var", "ℕ"):
                raise ProofError("type", "a bound variable has the type ℕ in the existing files")
            self.lookup("ℕ")
            v = self.variable(t[1])
            return (k, v[1], self.statement(t[3], env.number(t[1], v)))
        if k == "arrow":
            return (k, self.statement(t[1], env), self.statement(t[2], env))
        if k in ("prod", "sum"):
            if k == "sum":
                self.operator("⊎")
            return (k, self.statement(t[1], env), self.statement(t[2], env))
        if k == "rel":
            self.operator(t[1])
            a, b = self.nat(t[2], env), self.nat(t[3], env)
            if t[1] == "≡":
                return ("eq", a, b)
            return ("le", fold(("app", "suc", (a,))) if t[1] == "<" else a, b)
        if k == "let":
            if t[2] is not None:
                raise ProofError("type", "a `let` in a statement has no type in the existing files")
            return self.statement(t[4], env.number(t[1], self.nat(t[3], env)))
        if k == "var" and self.lookup(t[1]).kind == "record":
            return ("recty", t[1])
        raise ProofError("type", "expected a statement")

    # ----- declarations -----

    def check_decl(self, d: Decl) -> None:
        g = Global(d.kind, d.name, self.module.name, d)
        if d.kind == "abbrev":
            arity, t = 0, d.type
            while t[0] == "arrow":
                if t[1] != ("var", "ℕ"):
                    raise ProofError("type", "an abbreviation has the type ℕ → … → ℕ")
                arity, t = arity + 1, t[2]
            if t != ("var", "ℕ"):
                raise ProofError("type", "an abbreviation has the type ℕ → … → ℕ")
            self.lookup("ℕ")
            if arity != len(d.params):
                raise ProofError("arity", f"the type has {arity} arguments, the definition has {len(d.params)}")
            self.nat(d.body, Env({p: self.variable(p) for p in d.params}))
        elif d.kind == "record":
            names = [x for x, _ in d.body]
            for x in names:
                if names.count(x) > 1:
                    raise ProofError("duplicate", f"the field `{x}` is defined two times")
            for _, t in d.body:
                self.statement(t, Env())
        elif d.type[0] == "var" and d.type[1] in self.scope and self.scope[d.type[1]].kind == "record":
            d.kind = g.kind = "value"
            self.check_record_value(d)
        else:
            self.check_theorem(d)
        self.scope[d.name] = g
        self.used.add(d.name)
        self.exports[d.name] = g

    def check_record_value(self, d: Decl) -> None:
        if d.params or d.body[0] != "record":
            raise ProofError("type", "a value of a record type is `record { … }`")
        record = self.lookup(d.type[1]).decl
        wanted = dict(record.body)
        given = [x for x, _ in d.body[1]]
        for x in given:
            if given.count(x) > 1:
                raise ProofError("duplicate", f"the field `{x}` has two values")
            if x not in wanted:
                raise ProofError("name", f"the record {record.name} has no field `{x}`")
        for x in wanted:
            if x not in given:
                raise ProofError("arity", f"the field `{x}` has no value")
        for x, e in d.body[1]:
            goal = self.statement(wanted[x], Env())
            found, pending = self.spine(e, Env())
            if pending or canonical(found) != canonical(goal):
                raise ProofError("type", f"field `{x}`: the statement is {show(found)}, the record needs {show(goal)}")

    def check_theorem(self, d: Decl) -> None:
        self.statement(d.type, Env())
        env, t = Env(), d.type
        for p in d.params:
            if t[0] == "pi":
                v = self.variable(p)
                # The statement can use another name for the same argument.
                env = env.number(t[1], v).number(p, v) if t[1] != p else env.number(p, v)
                t = t[3]
            elif t[0] == "arrow":
                env = Env(env.numbers, env.proofs)
                env.proofs[p] = self.statement(t[1], env)
                t = t[2]
            else:
                raise ProofError("arity", f"the definition has the argument `{p}` that the statement does not have")
        rest = t
        while rest[0] == "let":
            rest = rest[4]
        if rest[0] in ("pi", "arrow"):
            raise ProofError("arity", f"the statement has more than {len(d.params)} arguments")
        self.prove(d.body, self.statement(t, env), env)

    # ----- proofs -----

    def open_implicit(self, t):
        while t[0] == "ipi":
            unknown = ("meta", next(self.fresh))
            t = replace(t[2], lambda v, x=t[1]: unknown if v == ("var", x) else v)
        return t

    def spine(self, e, env: Env):
        """The statement of a lemma with its arguments, and the arguments that are proofs."""
        if e[0] == "var":
            if e[1] in env.proofs:
                return env.proofs[e[1]], []
            if e[1] in env.numbers or e[1] in TACTICS:
                raise ProofError("type", f"`{e[1]}` does not give a statement here")
            g = self.lookup(e[1])
            if g.kind == "lemma":
                return self.project.library.statement(g.type, Env()), []
            if g.kind in ("theorem", "value"):
                owner = self.project.checked(g.module) if g.module != self.module.name else self
                return owner.statement(g.decl.type, Env()), []
            raise ProofError("type", f"`{e[1]}` is not a proof")
        if e[0] == "app":
            t, pending = self.spine(e[1], env)
            for a in e[2]:
                t = self.open_implicit(t)
                if t[0] == "pi":
                    value = self.nat(a, env)
                    t = replace(t[2], lambda v, x=t[1], y=value: y if v == ("var", x) else v)
                elif t[0] == "arrow":
                    pending = [*pending, (a, t[1])]
                    t = t[2]
                else:
                    raise ProofError("arity", "a lemma has too many arguments")
            return t, pending
        if e[0] == "proj":
            t, pending = self.spine(e[1], env)
            t = self.open_implicit(t)
            if t[0] != "prod":
                raise ProofError("type", f".{e[2]} needs a pair")
            return t[e[2]], pending
        raise ProofError("type", "expected a lemma")

    @staticmethod
    def needs_goal(e) -> bool:
        """True if a proof has a statement only from its place."""
        head = e[1] if e[0] == "app" else e
        return e[0] in ("pair", "lam", "let") or head in (("var", "omega"), ("var", "grind"), ("var", "refl"))

    def infer(self, e, env: Env):
        if e[0] == "trans":
            self.operator("∙")
            p, q = self.infer(e[1], env), self.infer(e[2], env)
            if p[0] != "eq" or q[0] != "eq":
                raise ProofError("type", "`∙` joins two equations")
            if canonical(p[2]) != canonical(q[1]):
                raise ProofError("type", f"`∙` joins {show(p)} and {show(q)}")
            self.steps["path"] += 1
            return ("eq", p[1], q[2])
        if e[0] == "app" and e[1] in (("var", "sym"), ("var", "ap")):
            self.lookup(e[1][1])
            if len(e[2]) != (1 if e[1][1] == "sym" else 2):
                raise ProofError("arity", f"`{e[1][1]}` has a wrong number of arguments")
            p = self.infer(e[2][-1], env)
            if p[0] != "eq":
                raise ProofError("type", f"`{e[1][1]}` needs an equation")
            self.steps["path"] += 1
            if e[1][1] == "sym":
                return ("eq", p[2], p[1])
            f = e[2][0]
            if f[0] != "lam":
                raise ProofError("type", "`ap` needs a function `λ n. …`")
            return ("eq", *(self.nat(f[2], env.number(f[1], x)) for x in p[1:]))
        return self.solve(e, env, None)

    def solve(self, e, env: Env, goal):
        """Applies a lemma. Finds the implicit arguments from the goal and from the proofs."""
        t, pending = self.spine(e, env)
        t = self.open_implicit(t)
        if t[0] in ("pi", "arrow"):
            raise ProofError("arity", "a lemma has too few arguments")
        known: dict = {}

        def fill(p):
            return replace(p, lambda v: known.get(v, v))

        wanted = [(p, self.infer(a, env)) for a, p in pending if not self.needs_goal(a)]
        if goal is not None:
            wanted.append((t, goal))
        while wanted:
            left = []
            for p, found in wanted:
                p = fill(p)
                if not has_unknown(p):
                    if canonical(p) != canonical(found):
                        raise ProofError("type", f"a lemma has {show(p)}, but the file needs {show(found)}")
                elif not self.match(p, found, known):
                    left.append((p, found))
            if len(left) == len(wanted):
                p, found = left[0]
                raise ProofError("type", f"a lemma has {show(p)}, but the file needs {show(found)}")
            wanted = left
        for a, p in pending:
            if self.needs_goal(a):
                p = fill(p)
                if has_unknown(p):
                    raise ProofError("type", f"the statement of an argument is not known: {show(p)}")
                self.prove(a, p, env)
        self.steps["lemma"] += bool(pending or e[0] != "var" or e[1] not in env.proofs)
        t = fill(t)
        if has_unknown(t):
            raise ProofError("type", f"the implicit arguments are not known: {show(t)}")
        return t

    def match(self, p, t, known: dict) -> bool:
        """Finds values for the unknowns of `p`. Changes `known` only if `p` matches `t`."""
        found = dict(known)

        def go(p, t) -> bool:
            if p[0] == "meta":
                if p in found:
                    return canonical(found[p]) == canonical(t)
                found[p] = t
                return True
            if p[0] != t[0] or len(p) != len(t):
                return False
            for x, y in zip(p[1:], t[1:]):
                if isinstance(x, tuple) and x and isinstance(x[0], tuple):
                    if len(x) != len(y) or not all(go(a, b) for a, b in zip(x, y)):
                        return False
                elif isinstance(x, tuple):
                    if not isinstance(y, tuple) or not go(x, y):
                        return False
                elif x != y:
                    return False
            return True

        if go(p, t):
            known.update(found)
            return True
        return False

    def facts(self, e, env: Env) -> list:
        if e[0] == "pair":
            return [f for x in e[1] for f in self.facts(x, env)]
        if self.needs_goal(e):
            raise ProofError("step", "a fact for `omega` must be a proof with a known statement")
        return [self.infer(e, env)]

    def prove(self, e, goal, env: Env) -> None:
        if e[0] == "let":
            _, x, t, value, body = e
            if t is None:
                raise ProofError("type", f"the step `{x}` has no statement")
            claim = self.statement(t, env)
            try:
                self.prove(value, claim, env)
            except ProofError as err:
                raise ProofError(err.kind, f"step `{x}`: {err.message}", err.line) from None
            self.prove(body, goal, env.proof(x, claim))
            return
        head = e[1] if e[0] == "app" else e
        if head in (("var", "omega"), ("var", "grind")):
            args = e[2] if e[0] == "app" else ()
            if len(args) > 1:
                raise ProofError("arity", f"`{head[1]}` gets one argument. Put several facts in a pair.")
            self.arithmetic_step(head[1], self.facts(args[0], env) if args else [], goal)
            return
        if e == ("var", "refl"):
            self.lookup("refl")
            if goal[0] != "eq" or canonical(goal[1]) != canonical(goal[2]):
                raise ProofError("type", f"`refl` does not show {show(goal)}")
            self.steps["refl"] += 1
            return
        if e[0] == "pair":
            if goal[0] != "prod" or len(e[1]) != 2:
                raise ProofError("type", f"a pair does not show {show(goal)}")
            self.prove(e[1][0], goal[1], env)
            self.prove(e[1][1], goal[2], env)
            return
        if e[0] in ("trans",) or (e[0] == "app" and e[1] in (("var", "sym"), ("var", "ap"))):
            found = self.infer(e, env)
            if canonical(found) != canonical(goal):
                raise ProofError("type", f"the proof shows {show(found)}, but the file needs {show(goal)}")
            return
        if e[0] not in ("var", "app", "proj"):
            raise ProofError("type", "expected a proof")
        self.solve(e, env, goal)

    def arithmetic_step(self, tactic: str, facts: list, goal) -> None:
        where = f"{self.module.name}.{self.current}"
        if Arithmetic.implies(facts, goal):
            self.steps[tactic] += 1
        elif Arithmetic.implies(facts, goal, extended=True):
            self.steps[tactic] += 1
            self.weak_steps.append(where)
        elif tactic == "grind":
            self.steps["grind, not derived"] += 1
            self.open_steps.append(where)
        else:
            given = "; ".join(map(show, facts)) or "no facts"
            raise ProofError("step", f"`omega` does not follow: {show(goal)} from {given}")


class LibraryChecker(ModuleChecker):
    """Gives the statements of the library lemmas."""

    def __init__(self, project: "Project"):
        super().__init__(Module("library", "-- library\n"), project)
        self.scope = {n: library_global(m, n) for m, names in LIBRARY.items() for n in names}


class Project:
    """All files of a `verification/src` directory."""

    def __init__(self, sources: dict[str, str], name: str = "rattlecraft", base: Project | None = None):
        """`base` is a project that is already checked. Files with no change keep its results."""
        self.name = name
        same = {n for n in sources if base and n in base.modules and base.modules[n].text == sources[n]}
        self.modules = {n: base.modules[n] if n in same else Module(n, text) for n, text in sources.items()}
        self.checkers: dict[str, ModuleChecker] = {}
        while base:
            changed = {n for n in same if any(i.module.partition(".")[2] not in same for i in self.modules[n].imports if i.module.startswith(f"{name}."))}
            if not changed:
                self.checkers = {n: base.checkers[n] for n in same}
                break
            same -= changed
        self.active: list[str] = []
        self.errors: list[tuple[str, ProofError]] = []
        self.library = LibraryChecker(self)
        self.listed = [n for n, _ in self.modules["Lib"].submodules] if "Lib" in self.modules else []
        if "Lib" not in self.modules:
            self.errors.append(("Lib", ProofError("import", "the file Lib.antt does not exist")))
        else:
            for n, line in self.modules["Lib"].submodules:
                if n not in self.modules:
                    self.errors.append(("Lib", ProofError("import", f"the module {n} has no file", line)))
                if self.listed.count(n) > 1:
                    self.errors.append(("Lib", ProofError("duplicate", f"the module {n} is listed two times", line)))
        for n, m in self.modules.items():
            if n != "Lib" and n not in self.listed:
                self.errors.append((n, ProofError("import", f"Lib.antt has no line `pub mod {n}`")))
            if n != "Lib" and m.submodules:
                self.errors.append((n, ProofError("syntax", "only Lib.antt has `pub mod` lines")))
        for n in self.modules:
            self.checked(n)
        for n, c in self.checkers.items():
            self.errors += [(n, e) for e in c.errors]

    @classmethod
    def load(cls, directory: Path) -> "Project":
        files = sorted(directory.glob("*.antt"))
        return cls({f.stem: f.read_text(encoding="utf-8") for f in files})

    def checked(self, name: str) -> ModuleChecker | None:
        if name not in self.modules or name in self.active:
            return None
        if name not in self.checkers:
            self.active.append(name)
            c = ModuleChecker(self.modules[name], self)
            c.run()
            self.active.pop()
            self.checkers[name] = c
        return self.checkers[name]

    def order(self) -> list[str]:
        return [n for n in self.listed if n in self.checkers]

    def theorems(self) -> list[tuple[str, Decl]]:
        return [(n, d) for n in self.order() for d in self.modules[n].decls if d.kind == "theorem"]

    def cone(self, module: str, value: str) -> set[str]:
        """The theorems that a value uses, directly or through other proofs."""
        uses = {}
        for n in self.order():
            for x, names in self.checkers[n].uses.items():
                uses[x] = names
        out: set[str] = set()
        todo = [value]
        while todo:
            for x in uses.get(todo.pop(), ()):
                if x not in out:
                    out.add(x)
                    todo.append(x)
        return out


# ---------------------------------------------------------------------------
# Numbers
# ---------------------------------------------------------------------------


class Undefined(Exception):
    """A division by zero, or a subtraction below zero in a copy."""


def _monus(a: int, b: int) -> int:
    return a - b if a > b else 0


def _minus(a: int, b: int) -> int:
    if a < b:
        raise Undefined(f"{a} - {b} is below zero")
    return a - b


def _div(a: int, b: int) -> int:
    if b == 0:
        raise Undefined(f"{a} / 0")
    return a // b


def _mod(a: int, b: int) -> int:
    if b == 0:
        raise Undefined(f"{a} % 0")
    return a % b


SPACE = {"_monus": _monus, "_minus": _minus, "_div": _div, "_mod": _mod, "min": min, "max": max}


def mangle(name: str) -> str:
    return name.replace("-", "__")


class Compiler:
    """Translates AnTT expressions of one module into Python functions."""

    def __init__(self, checker: ModuleChecker):
        self.checker = checker
        self.space = dict(SPACE)

    def nat(self, e, local) -> str:
        k = e[0]
        if k == "num":
            return str(e[1])
        if k == "var":
            return f"v_{mangle(e[1])}" if e[1] in local else self.call(e[1], ())
        if k == "app":
            name = e[1][1]
            if name == "cond":
                a, b = (self.nat(x, local) for x in e[2][0][2])
                return f"({self.nat(e[2][1], local)} if {a} < {b} else {self.nat(e[2][2], local)})"
            return self.call(name, [self.nat(a, local) for a in e[2]])
        if k == "bin":
            a, b = self.nat(e[2], local), self.nat(e[3], local)
            function = {"-": "_monus", "/": "_div", "%": "_mod"}.get(e[1])
            return f"{function}({a}, {b})" if function else f"({a} {e[1]} {b})"
        _, x, _, value, body = e
        return f"(lambda v_{mangle(x)}: {self.nat(body, local | {x})})({self.nat(value, local)})"

    def call(self, name: str, args) -> str:
        if name == "suc":
            return f"({args[0]} + 1)"
        if name in ("min", "max"):
            return f"{name}({args[0]}, {args[1]})"
        g = self.checker.scope[name]
        self.space[f"f_{mangle(name)}"] = function_of(self.checker.project, g)
        return f"f_{mangle(name)}({', '.join(args)})"

    def prop(self, t, local) -> str:
        k = t[0]
        if k == "rel":
            op = {"≤": "<=", "<": "<", "≡": "=="}[t[1]]
            return f"({self.nat(t[2], local)} {op} {self.nat(t[3], local)})"
        if k == "let":
            return f"(lambda v_{mangle(t[1])}: {self.prop(t[4], local | {t[1]})})({self.nat(t[3], local)})"
        if k == "arrow":
            return f"(not {self.prop(t[1], local)} or {self.prop(t[2], local)})"
        return f"({self.prop(t[1], local)} {'and' if k == 'prod' else 'or'} {self.prop(t[2], local)})"

    def function(self, names, source: str):
        args = ", ".join(f"v_{mangle(x)}" for x in names)
        return eval(f"lambda {args}: {source}", self.space)  # the source comes from the parser above


def function_of(project: Project, g: Global):
    """The Python function of an abbreviation."""
    if g.function is None:
        c = Compiler(project.checked(g.module))
        g.function = c.function(g.decl.params, c.nat(g.decl.body, set(g.decl.params)))
    return g.function


class Statement:
    """A theorem as Python functions."""

    def __init__(self, checker: ModuleChecker, name: str, t):
        self.name = name
        c = Compiler(checker)
        self.vars: list[str] = []
        self.hyps: list = []
        self.sides: list = []  # both sides of each hypothesis that is one relation
        self.hyp_vars: list[list[int]] = []
        lets: list[tuple[str, str]] = []
        local: set[str] = set()

        def wrap(source: str) -> str:
            for x, value in reversed(lets):
                source = f"(lambda v_{mangle(x)}: {source})({value})"
            return source

        hyps = []
        while True:
            if t[0] in ("pi", "ipi"):
                self.vars.append(t[1])
                local.add(t[1])
                t = t[3]
            elif t[0] == "arrow":
                hyps.append((t[1], len(lets)))
                self.hyps.append(wrap(c.prop(t[1], local)))
                self.sides.append(
                    (t[1][1], wrap(f"({c.nat(t[1][2], local)}, {c.nat(t[1][3], local)})")) if t[1][0] == "rel" else None
                )
                t = t[2]
            elif t[0] == "let":
                lets.append((t[1], c.nat(t[3], local)))
                local.add(t[1])
                t = t[4]
            else:
                break
        conclusion = wrap(c.prop(t, local))
        self.hyp_vars = [[i for i, x in enumerate(self.vars) if _mentions(h, x)] or [*range(len(self.vars))] for h, _ in hyps]
        self.all_hyps = c.function(self.vars, " and ".join(self.hyps) or "True")
        self.hyps = [c.function(self.vars, h) for h in self.hyps]
        self.sides = [s and (s[0], c.function(self.vars, s[1])) for s in self.sides]
        self.conclusion = c.function(self.vars, conclusion)


def _mentions(t, name: str) -> bool:
    return isinstance(t, tuple) and (t == ("var", name) or any(_mentions(x, name) for x in t))


def constants(t) -> set[int]:
    """The numbers in a normal form."""
    if not isinstance(t, tuple):
        return set()
    if t and t[0] == "num":
        return {t[1]}
    return set().union(*map(constants, t)) if t else set()


# ----- copies -----


class Copy:
    """The `--@` lines above one declaration."""

    def __init__(self, decl: Decl):
        self.definition: tuple[str, list[str], str] | None = None
        self.statement: tuple[list[str], list[str], str] | None = None
        self.engine: list[str] = []
        parts: list[tuple[int, str]] = []
        for line, text in decl.notes:
            word = text.split(maxsplit=1)[0] if text.strip() else ""
            if word in ("def", "forall", "engine"):
                parts.append((line, text.strip()))
            elif parts:
                parts[-1] = (parts[-1][0], f"{parts[-1][1]} {text.strip()}")
            else:
                raise ProofError("copy", "a `--@` line starts with def, forall or engine", line)
        for line, text in parts:
            word, _, rest = text.partition(" ")
            if word == "def":
                m = re.fullmatch(r"(\w+)\(([^)]*)\) = (.+)", rest)
                if not m or self.definition:
                    raise ProofError("copy", "write one `--@ def name(x, y) = formula`", line)
                self.definition = (m[1], [x.strip() for x in m[2].split(",") if x.strip()], m[3])
            elif word == "forall":
                m = re.fullmatch(r"([\w ]*): (.+)", rest)
                if not m or self.statement:
                    raise ProofError("copy", "write one `--@ forall x y: hypothesis; hypothesis => conclusion`", line)
                hyps, arrow, conclusion = m[2].rpartition("=>")
                self.statement = (m[1].split(), [h.strip() for h in hyps.split(";")] if arrow else [], conclusion.strip())
            else:
                self.engine += [x.strip() for x in rest.split(",")]


class CopyCompiler:
    """Translates the formulas of copies. It shares no code with the AnTT translation."""

    BINARY = {ast.Add: "+", ast.Mult: "*"}
    COMPARE = {ast.Lt: "<", ast.LtE: "<=", ast.Gt: ">", ast.GtE: ">=", ast.Eq: "==", ast.NotEq: "!="}

    def __init__(self, checker: ModuleChecker):
        self.checker = checker
        self.space = dict(SPACE)

    def fail(self, message: str):
        raise ProofError("copy", message)

    def source(self, text: str, names) -> str:
        try:
            tree = ast.parse(text, mode="eval")
        except SyntaxError as e:
            raise ProofError("copy", f"`{text}` is not a formula: {e.msg}") from None
        return self.node(tree.body, set(names))

    def node(self, n, names) -> str:
        def go(x):
            return self.node(x, names)

        if isinstance(n, ast.Constant) and type(n.value) is int:
            return str(n.value)
        if isinstance(n, ast.Name):
            return f"v_{n.id}" if n.id in names else self.call(n.id, [])
        if isinstance(n, ast.BinOp):
            a, b = go(n.left), go(n.right)
            if type(n.op) in self.BINARY:
                return f"({a} {self.BINARY[type(n.op)]} {b})"
            function = {ast.Sub: "_minus", ast.Div: "_div", ast.Mod: "_mod"}.get(type(n.op))
            return f"{function}({a}, {b})" if function else self.fail("a formula uses + - * / % only")
        if isinstance(n, ast.Compare):
            values = [go(n.left), *map(go, n.comparators)]
            pairs = zip(values, n.ops, values[1:])
            return "(" + " and ".join(f"{a} {self.COMPARE[type(op)]} {b}" for a, op, b in pairs) + ")"
        if isinstance(n, ast.BoolOp):
            return "(" + (" and " if isinstance(n.op, ast.And) else " or ").join(map(go, n.values)) + ")"
        if isinstance(n, ast.IfExp):
            return f"({go(n.body)} if {go(n.test)} else {go(n.orelse)})"
        if isinstance(n, ast.Call) and isinstance(n.func, ast.Name) and not n.keywords:
            return self.call(n.func.id, [go(a) for a in n.args])
        return self.fail(f"a formula cannot use {type(n).__name__}")

    def call(self, name: str, args) -> str:
        if name in ("min", "max", "monus") and len(args) == 2:
            return f"{'_monus' if name == 'monus' else name}({', '.join(args)})"
        g = self.checker.scope.get(name)
        if g is None or g.kind != "abbrev":
            self.fail(f"`{name}` is not a definition in this file")
        if len(args) != g.arity:
            self.fail(f"`{name}` needs {g.arity} arguments and has {len(args)}")
        self.space[f"c_{name}"] = copy_of(self.checker.project, g)
        return f"c_{name}({', '.join(args)})"

    def function(self, names, source: str):
        return eval(f"lambda {', '.join('v_' + x for x in names)}: {source}", self.space)


def copy_of(project: Project, g: Global):
    """The Python function of the copy of an abbreviation."""
    if g.copy is None:
        copy = Copy(g.decl)
        if copy.definition is None:
            raise ProofError("copy", f"`{g.name}` has no `--@ def` line")
        name, params, text = copy.definition
        if name != g.name or len(params) != g.arity:
            raise ProofError("copy", f"the `--@ def` line does not belong to `{g.name}`")
        c = CopyCompiler(project.checked(g.module))
        g.copy = c.function(params, c.source(text, params))
    return g.copy


# ----- samples -----


@dataclass
class Budget:
    box: int = 30_000  # samples in the box of small numbers
    grid: int = 15_000  # samples in the grid of critical numbers
    random: int = 3_000  # random samples that satisfy the hypotheses
    needed: int = 400  # attempts to show that a hypothesis is necessary


@dataclass
class Result:
    module: str
    name: str
    box: int = 0
    box_side: int = 0
    grid: int = 0
    random: int = 0
    satisfied: int = 0  # samples in which all hypotheses are true
    largest: int = 0
    not_needed: list[int] = field(default_factory=list)
    has_copy: bool = False
    error: str = ""


def value_or_none(f, values):
    try:
        return f(*values)
    except Undefined:
        return None


class Sampler:
    """Makes numbers that satisfy the hypotheses of a statement."""

    def __init__(self, s: Statement, numbers: set[int], rng: random.Random):
        self.s = s
        self.rng = rng
        near = {0, 1, 2, 3}
        for n in numbers:
            near |= {max(n - 1, 0), n, n + 1}
        self.critical = sorted(near)

    def start(self) -> int:
        r = self.rng.random()
        if r < 0.3:
            return self.rng.randrange(20)
        if r < 0.55:
            return self.rng.choice(self.critical)
        return self.rng.getrandbits(self.rng.randint(1, 40))

    def holds(self, i: int, values, x: int, v: int) -> bool:
        old, values[x] = values[x], v
        ok = value_or_none(self.s.hyps[i], values)
        values[x] = old
        return bool(ok)

    def sample(self, skip: int | None = None) -> list[int] | None:
        """Starts with random numbers and changes one number at a time."""
        values = [self.start() for _ in self.s.vars]
        if self.rng.random() < 0.3:
            # Equal numbers satisfy many equations.
            pool = values[: self.rng.randint(2, 3)]
            values = [self.rng.choice(pool) for _ in values]
        for _ in range(4 * len(self.s.hyps) + 1):
            bad = [i for i, h in enumerate(self.s.hyps) if i != skip and not value_or_none(h, values)]
            if not bad:
                return values
            i = self.rng.choice(bad)
            self.repair(i, self.rng.choice(self.s.hyp_vars[i]), values)
        return None

    def repair(self, i: int, x: int, values) -> None:
        """Changes number `x` so that hypothesis `i` holds, if a change of `x` can do this."""
        side = self.s.sides[i]
        if side and side[0] == "≡":
            v = self.root(side[1], values, x)
            if v is not None:
                values[x] = v
                return
        bad = values[x]
        if self.holds(i, values, x, 0):
            good = 0
            while bad - good > 1:
                mid = (good + bad) // 2
                if self.holds(i, values, x, mid):
                    good = mid
                else:
                    bad = mid
            values[x] = good if self.rng.random() < 0.5 else self.rng.randint(0, good)
            return
        for e in range(0, 64, 4):
            good = values[x] + (1 << e)
            if self.holds(i, values, x, good):
                while good - bad > 1:
                    mid = (good + bad) // 2
                    if self.holds(i, values, x, mid):
                        good = mid
                    else:
                        bad = mid
                more = good + self.rng.getrandbits(self.rng.randint(1, 20))
                values[x] = more if self.rng.random() < 0.5 and self.holds(i, values, x, more) else good
                return
        values[x] = self.start()

    def root(self, sides, values, x: int) -> int | None:
        """A value of number `x` that makes both sides equal, if the sides are monotone in it."""

        def difference(v: int) -> int:
            old, values[x] = values[x], v
            pair = value_or_none(sides, values)
            values[x] = old
            return 0 if pair is None else pair[0] - pair[1]

        low, high = 0, 1
        first = difference(0)
        if first == 0:
            return 0
        while (difference(high) > 0) == (first > 0) and difference(high) != 0:
            low, high = high, high * 16
            if high > 1 << 64:
                return None
        while high - low > 1:
            mid = (low + high) // 2
            if (difference(mid) > 0) == (first > 0) and difference(mid) != 0:
                low = mid
            else:
                high = mid
        return high if difference(high) == 0 else None


class NumberTest:
    """Tests one theorem with numbers, and compares it with its copy."""

    def __init__(self, checker: ModuleChecker, decl: Decl, budget: Budget, seed: int):
        self.budget = budget
        self.rng = random.Random(f"{seed}/{checker.module.name}/{decl.name}")
        self.s = Statement(checker, decl.name, decl.type)
        self.result = Result(checker.module.name, decl.name)
        normal = checker.statement(decl.type, Env())
        self.sampler = Sampler(self.s, constants(normal), self.rng)
        self.copy = None
        copy = Copy(decl)
        if copy.statement:
            names, hyps, conclusion = copy.statement
            if names != self.s.vars:
                raise ProofError("copy", f"the copy has the variables {names}, the theorem has {self.s.vars}")
            if len(hyps) != len(self.s.hyps):
                raise ProofError("copy", f"the copy has {len(hyps)} hypotheses, the theorem has {len(self.s.hyps)}")
            c = CopyCompiler(checker)
            condition = " and ".join(c.source(h, names) for h in hyps) or "True"
            self.copy = (c.function(names, condition), c.function(names, c.source(conclusion, names)))
            self.result.has_copy = True

    def describe(self, values) -> str:
        return ", ".join(f"{x} = {v}" for x, v in zip(self.s.vars, values)) or "no variables"

    def check(self, values) -> bool:
        """Checks one sample. Returns true if the sample satisfies the hypotheses."""
        holds = value_or_none(self.s.all_hyps, values)
        if self.copy:
            copied = value_or_none(self.copy[0], values)
            if bool(holds) != bool(copied):
                raise ProofError("copy", f"the hypotheses and their copy differ for {self.describe(values)}")
        if holds:
            truth = value_or_none(self.s.conclusion, values)
            if truth is None:
                raise ProofError("numbers", f"the statement divides by zero for {self.describe(values)}")
            if not truth:
                raise ProofError("numbers", f"the statement is false for {self.describe(values)}")
        if self.copy:
            try:
                copied = self.copy[1](*values)
            except Undefined as e:
                if holds:
                    raise ProofError("copy", f"the copy is not defined for {self.describe(values)}: {e}") from None
                return False
            if not holds:
                truth = value_or_none(self.s.conclusion, values)
            if truth is not None and truth != copied:
                raise ProofError("copy", f"the conclusion and its copy differ for {self.describe(values)}")
        return bool(holds)

    def run(self) -> Result:
        r, n = self.result, len(self.s.vars)
        if n == 0:
            self.check(())
            r.satisfied = r.box = 1
            return r
        side = int(self.budget.box ** (1 / n) + 1e-9)
        for values in itertools.product(range(side), repeat=n):
            r.satisfied += self.check(values)
        r.box, r.box_side = side**n, side
        k = max(int(self.budget.grid ** (1 / n) + 1e-9), 2)
        axes = []
        for _ in range(n):
            c = self.sampler.critical
            axes.append(c if len(c) <= k else self.rng.sample(c, k))
        for values in itertools.product(*axes):
            r.satisfied += self.check(values)
            r.grid += 1
        for _ in range(4 * self.budget.random):
            values = self.sampler.sample()
            if values is not None:
                self.check(values)
                r.random += 1
                r.satisfied += 1
                r.largest = max(r.largest, *values)
            if r.random >= self.budget.random:
                break
        if r.satisfied == 0:
            raise ProofError("numbers", "no sample satisfies the hypotheses")
        if r.random < self.budget.random // 4:
            raise ProofError("numbers", f"only {r.random} random samples satisfy the hypotheses")
        for i in range(len(self.s.hyps)):
            if not self.is_needed(i):
                r.not_needed.append(i)
        return r

    def is_needed(self, i: int) -> bool:
        """True if the conclusion is false or not defined for a sample without hypothesis `i`."""
        for _ in range(self.budget.needed):
            values = self.sampler.sample(skip=i)
            if values is None:
                continue
            for x in self.s.hyp_vars[i]:
                for v in (values[x], 0, 1, *self.rng.sample(self.sampler.critical, min(3, len(self.sampler.critical))), self.sampler.start()):
                    old, values[x] = values[x], v
                    others = all(value_or_none(h, values) for j, h in enumerate(self.s.hyps) if j != i)
                    if others and not value_or_none(self.s.conclusion, values):
                        return True
                    values[x] = old
        return False


def test_definition(checker: ModuleChecker, decl: Decl, budget: Budget, seed: int) -> int:
    """Compares an abbreviation with its copy."""
    g = checker.scope[decl.name]
    f, copy = function_of(checker.project, g), copy_of(checker.project, g)
    rng = random.Random(f"{seed}/{decl.name}")
    env = Env({p: ("var", p) for p in decl.params})
    near = {0, 1, 2, 3}
    for n in constants(checker.nat(decl.body, env)):
        near |= {max(n - 1, 0), n, n + 1}
    points = [[rng.choice(sorted(near)) if rng.random() < 0.5 else rng.getrandbits(rng.randint(1, 40)) for _ in decl.params] for _ in range(budget.random)]
    side = int(budget.grid ** (1 / max(len(decl.params), 1)))
    compared = 0
    for values in itertools.chain(itertools.product(range(side), repeat=len(decl.params)), points):
        a, b = value_or_none(f, values), value_or_none(copy, values)
        if b is None:
            continue
        compared += 1
        if a != b:
            raise ProofError("copy", f"{decl.name}{tuple(values)} is {a}, and the copy gives {b}")
    if compared < budget.random // 2:
        raise ProofError("copy", f"the copy of {decl.name} is defined for only {compared} samples")
    return compared


def test_library(seed: int) -> int:
    """Checks with numbers that the library lemmas, as this program writes them, are true."""
    project = Project({"Lib": "-- empty\n"})
    count = 0
    for name, text in LEMMAS["native.Nat"].items():
        decl = Decl("theorem", name, 0, parse_type(text))
        r = NumberTest(project.library, decl, Budget(5_000, 2_000, 1_000, 0), seed).run()
        count += r.satisfied
    return count


# ---------------------------------------------------------------------------
# Links between the definitions and the engine
# ---------------------------------------------------------------------------

SOURCES = ROOT / "verification" / "src"
LINKS = ROOT / "verification" / "links.txt"
VECTORS = ROOT / "verification" / "vectors.tsv"
ENGINE = ROOT / "rust-engine" / "src"
RUST_TEST = ROOT / "rust-engine" / "tests" / "verification_formulas.rs"
SAMPLES_PER_LINK = 24
# The number in the hash of a table for arguments where the definition divides by zero.
UNDEFINED = 0xFFFFFFFFFFFFFFFF


@dataclass
class Link:
    """One line of `verification/links.txt`."""

    module: str
    name: str
    engine: str
    axes: list[tuple[int, int]]  # the largest value and the step of each argument
    line: int


def read_links(text: str) -> list[Link]:
    links = []
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        words = line.split()
        m = re.fullmatch(r"(\w+)\.(\w+)", words[0])
        if len(words) < 2 or not m or not all(re.fullmatch(r"\d+(/\d+)?", w) for w in words[2:]):
            raise ProofError("vectors", "write `Module.name engine::function limit limit/step`", number)
        axes = [(int(w.split("/")[0]), int((w.split("/") + ["0"])[1])) for w in words[2:]]
        links.append(Link(m[1], m[2], words[1], axes, number))
    return links


def make_vectors(project: Project, links: list[Link]) -> str:
    """Values of the AnTT definitions as text. The result is the same on each run."""
    out = [
        "# Values of the definitions in verification/src. tools/check_proofs.py --write-vectors writes this file.",
        "# definition <tab> arguments <tab> result",
        "# definition <tab> table limit/step ... <tab> number of values <tab> hash of all values in order",
    ]
    for link in links:
        checker = project.checked(link.module)
        g = checker.exports.get(link.name) if checker else None
        if g is None or g.kind != "abbrev":
            raise ProofError("vectors", f"{link.module}.{link.name} is not a definition", link.line)
        if len(link.axes) != g.arity:
            raise ProofError("vectors", f"{link.module}.{link.name} has {g.arity} arguments, the link has {len(link.axes)}", link.line)
        f = function_of(project, g)
        name = f"{link.module}.{link.name}"
        numbers = constants(checker.nat(g.decl.body, Env({p: ("var", p) for p in g.decl.params})))
        rng = random.Random(name)
        axes = []
        for limit, _ in link.axes:
            near = {0, 1, 2, limit, limit - 1, limit // 2} | {n + d for n in numbers for d in (-1, 0, 1)}
            axes.append(sorted(n for n in near if 0 <= n <= limit))
        seen: list[tuple[int, ...]] = []
        for i in range(8 * SAMPLES_PER_LINK if link.axes else 1):
            critical = i % 2 == 0
            point = tuple(rng.choice(a) if critical else rng.randint(0, limit) for a, (limit, _) in zip(axes, link.axes))
            if point not in seen:
                seen.append(point)
            if len(seen) == SAMPLES_PER_LINK:
                break
        for point in sorted(seen):
            value = value_or_none(f, point)
            if value is not None:
                out.append(f"{name}\t{' '.join(map(str, point))}\t{value}")
        if link.axes and all(step for _, step in link.axes):
            count, h = 0, 0xCBF29CE484222325
            for point in itertools.product(*(range(0, limit + 1, step) for limit, step in link.axes)):
                value = value_or_none(f, point)
                h = ((h ^ (UNDEFINED if value is None else value)) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
                count += 1
            out.append(f"{name}\ttable {' '.join(f'{a}/{b}' for a, b in link.axes)}\t{count}\t{h}")
    return "\n".join(out) + "\n"


def engine_item_exists(path: str, engine: Path = ENGINE) -> bool:
    """Looks for a public function, constant or method in the Rust source."""
    parts = path.split("::")
    here = engine
    file = None
    while parts:
        if (here / parts[0]).is_dir():
            here = here / parts.pop(0)
            file = here / "mod.rs"
        elif (here / f"{parts[0]}.rs").is_file():
            file = here / f"{parts.pop(0)}.rs"
            break
        else:
            break
    if file is None or not file.is_file() or not 1 <= len(parts) <= 2:
        return False
    text = file.read_text(encoding="utf-8")
    item = rf"\bpub (?:const )?(?:fn|const|struct|enum) {re.escape(parts[-1])}\b"
    if len(parts) == 1:
        return re.search(item, text) is not None
    if not re.search(rf"\bpub (?:struct|enum) {re.escape(parts[0])}\b", text):
        return False
    owner = re.compile(rf"\bimpl(?:<[^>]*>)? {re.escape(parts[0])}\b")
    files = [text] if owner.search(text) and re.search(item, text) else (f.read_text(encoding="utf-8") for f in engine.rglob("*.rs"))
    return any(owner.search(t) and re.search(item, t) for t in files)


class EngineNames:
    """The engine functions that the files name. A `?` marks a function of another branch."""

    def __init__(self, engine: Path = ENGINE):
        self.engine = engine
        self.known: dict[str, bool] = {}
        self.waiting: set[str] = set()  # not in this checkout
        self.arrived: set[str] = set()  # marked with `?`, but in this checkout

    def check(self, name: str, line: int) -> bool:
        """Returns true if the function must have a Rust test in this checkout."""
        later = name.startswith("?")
        name = name.lstrip("?")
        if name not in self.known:
            self.known[name] = engine_item_exists(name, self.engine)
        if self.known[name]:
            if later:
                self.arrived.add(name)
            return not later
        if not later:
            raise ProofError("engine", f"the engine has no public item `{name}`", line)
        self.waiting.add(name)
        return False


# ---------------------------------------------------------------------------
# The complete check
# ---------------------------------------------------------------------------


@dataclass
class Report:
    errors: list[tuple[str, ProofError]] = field(default_factory=list)
    results: dict[tuple[str, str], Result] = field(default_factory=dict)
    definitions: int = 0
    definition_samples: int = 0
    engine: EngineNames | None = None
    vectors: str = ""


def check_numbers(project: Project, budget: Budget, seed: int, report: Report) -> None:
    """Checks 3 and 4: numbers and copies."""
    for n in project.order():
        checker = project.checked(n)
        broken = {e.message.split(":")[0] for e in checker.errors}
        for d in checker.module.decls:
            if d.name in broken or d.kind not in ("abbrev", "theorem"):
                continue
            try:
                copy = Copy(d)
                if checker.module.has_copies:
                    if d.kind == "abbrev" and not copy.definition:
                        raise ProofError("copy", "the definition has no `--@ def` line", d.line)
                    if d.kind == "theorem" and not copy.statement:
                        raise ProofError("copy", "the theorem has no `--@ forall` line", d.line)
                if (copy.definition and d.kind != "abbrev") or (copy.statement and d.kind != "theorem"):
                    raise ProofError("copy", "the `--@` line does not fit to the declaration below it", d.line)
                if d.kind == "theorem":
                    report.results[n, d.name] = NumberTest(checker, d, budget, seed).run()
                elif copy.definition:
                    report.definitions += 1
                    report.definition_samples += test_definition(checker, d, budget, seed)
            except ProofError as e:
                report.errors.append((n, ProofError(e.kind, f"{d.name}: {e.message}", e.line or d.line)))


def check_engine(project: Project, report: Report, rust_test: str | None) -> None:
    """Checks that the named engine functions exist and that the Rust test names each theorem."""
    names = report.engine = EngineNames()
    for n in project.order():
        for d in project.modules[n].decls:
            try:
                copy = Copy(d)
                here = [names.check(x, d.line) for x in copy.engine]
                if any(here) and rust_test is not None and not re.search(rf"\b{d.name}\b", rust_test):
                    raise ProofError("engine", f"{d.name}: the Rust test does not name this theorem", d.line)
            except ProofError as e:
                report.errors.append((n, e))


def check_vectors(project: Project, links_text: str, current: str, rust_test: str | None, report: Report) -> None:
    """Check 5: the file with the values, and the engine functions in the list of links."""
    try:
        links = read_links(links_text)
        for link in links:
            if report.engine and report.engine.check(link.engine, link.line) and rust_test is not None:
                if f'"{link.module}.{link.name}"' not in rust_test:
                    raise ProofError("engine", f"the Rust test does not use {link.module}.{link.name}", link.line)
        report.vectors = make_vectors(project, links)
    except ProofError as e:
        report.errors.append(("links.txt", e))
        return
    if report.vectors != current:
        old, new = current.splitlines(), report.vectors.splitlines()
        line = next((i for i, (a, b) in enumerate(zip(old, new), 1) if a != b), min(len(old), len(new)) + 1)
        message = "the values do not agree with the definitions. Run with --write-vectors after a wanted change"
        report.errors.append(("vectors.tsv", ProofError("vectors", message, line)))


# ---------------------------------------------------------------------------
# Changed statements
# ---------------------------------------------------------------------------


def changed_statements(t):
    """Yields copies of a statement or a formula with one small change."""
    k = t[0]
    if k == "num":
        yield ("num", t[1] + 1)
        if t[1]:
            yield ("num", t[1] - 1)
        return
    if k == "rel":
        other = {"≤": ["<", "≡"], "<": ["≤"], "≡": ["≤", "<"]}[t[1]]
        for op in other:
            yield ("rel", op, t[2], t[3])
    if k == "bin":
        for op in {"+": "-", "-": "+", "*": "+", "/": "*", "%": "/"}[t[1]]:
            yield ("bin", op, t[2], t[3])
    if k in ("prod", "sum"):
        yield ("sum" if k == "prod" else "prod", t[1], t[2])
    if k == "app" and t[1] in (("var", "min"), ("var", "max")):
        yield ("app", ("var", "max" if t[1][1] == "min" else "min"), t[2])
    for i, x in enumerate(t):
        if isinstance(x, tuple) and x and isinstance(x[0], str) and x != ("var", "ℕ"):
            for y in changed_statements(x):
                yield t[:i] + (y,) + t[i + 1:]
        elif isinstance(x, tuple) and x and isinstance(x[0], tuple):
            for j, z in enumerate(x):
                for y in changed_statements(z):
                    yield t[:i] + (x[:j] + (y,) + x[j + 1:],) + t[i + 1:]


@dataclass
class ChangeCount:
    total: int = 0
    steps: int = 0  # the proof steps do not fit to the changed statement
    numbers: int = 0  # the changed statement is false for a sample
    copies: int = 0  # the changed statement and the copy differ for a sample
    missed: list[str] = field(default_factory=list)


def test_changes(project: Project, budget: Budget, seed: int) -> ChangeCount:
    """Counts how many small changes of the statements the program detects."""
    count = ChangeCount()
    for n in project.order():
        checker = project.checked(n)
        if not checker.module.has_copies:
            continue
        for d in checker.module.decls:
            if d.kind != "theorem":
                continue
            for i, t in enumerate(changed_statements(d.type)):
                count.total += 1
                changed = Decl(d.kind, d.name, d.line, t, d.params, d.body, d.notes)
                found = False
                try:
                    fresh = ModuleChecker(checker.module, project)
                    fresh.scope = {**checker.scope}
                    fresh.current = d.name
                    fresh.check_theorem(changed)
                except ProofError:
                    count.steps += 1
                    found = True
                for with_copy in (False, True):
                    try:
                        plain = Decl(d.kind, d.name, d.line, t, d.params, d.body, d.notes if with_copy else [])
                        NumberTest(checker, plain, budget, seed).run()
                    except ProofError as e:
                        found = True
                        if with_copy:
                            count.copies += e.kind == "copy"
                        else:
                            count.numbers += 1
                if not found:
                    count.missed.append(f"{n}.{d.name}, change {i + 1}")
    return count


# ---------------------------------------------------------------------------
# Self-test
# ---------------------------------------------------------------------------

# (error, file, text in the file, changed text, kind of the message). An empty old text means
# that the new text goes at the end of the file.
TYPICAL_ERRORS = [
    ("`let` without `in`", "Geom", "= omega htx in\n", "= omega htx\n", "syntax"),
    ("missing closing parenthesis", "Geom", "= (omega h, omega h)", "= (omega h, omega h", "syntax"),
    ("missing opening parenthesis", "Geom", "= (omega h, omega h)", "= omega h, omega h)", "syntax"),
    ("ASCII arrow", "Geom", "min_le_max : (a b : ℕ) →", "min_le_max : (a b : ℕ) ->", "syntax"),
    ("ASCII `<=`", "Geom", "min a b ≤ max a b", "min a b <= max a b", "syntax"),
    ("`=` for `≡`", "Geom", "min a b ≡ min b a", "min a b = min b a", "syntax"),
    ("operator without spaces", "Raster", "(W - 1) - ((W - 1) - x)", "(W-1) - ((W - 1) - x)", "name"),
    ("comment after code", "Geom", "min_le_max a b = omega", "min_le_max a b = omega -- done", "syntax"),
    ("tabulator", "Raster", "  let hwh : W * H", "\tlet hwh : W * H", "layout"),
    ("continuation line without indentation", "Raster", "  let hwh : W * H", "let hwh : W * H", "syntax"),
    ("missing definition", "Geom", "min_le_max a b = omega\n", "", "name"),
    ("missing type", "Geom", "pub min_le_max : (a b : ℕ) → min a b ≤ max a b\n", "", "syntax"),
    ("definition with another name", "Geom", "min_le_max a b = omega", "min_le_maxx a b = omega", "name"),
    ("reserved word as a name", "Compose", "eff_opacity op fill_op =", "eff_opacity op match =", "name"),
    ("undefined name in a proof", "Geom", "omega (f1, f2, f3)", "omega (f1, f2, f4)", "name"),
    ("undefined name in a statement", "Geom", "dim ≤ ((dim - 1) / TILE_SIZE + 1)", "dim ≤ ((dim - 1) / TILE + 1)", "name"),
    ("use before the definition", "Raster", "pub linear_index_lt :", "pub early : (W : ℕ) → 0 < W → 0 < W\nearly W h = mask_index_in_bounds W\n\npub linear_index_lt :", "name"),
    ("missing import", "Geom", "use add-mul, div-lt_iff_lt-mul,", "use div-lt_iff_lt-mul,", "name"),
    ("missing import of an operator", "Geom", "◌/◌, ◌<◌, ◌≤◌\nfrom native", "◌<◌, ◌≤◌\nfrom native", "import"),
    ("import that is not used", "Raster", "from std.Path use sym,", "from std.Path use ap, sym,", "import"),
    ("imports not in order", "Geom", "from std.Path use ap, sym,", "from std.Path use sym, ap,", "import"),
    ("unknown library module", "Geom", "from std.Path use", "from std.Paths use", "import"),
    ("unknown library lemma", "Geom", "use add-mul, div-lt_iff_lt-mul,", "use add-mull, div-lt_iff_lt-mul,", "import"),
    ("unknown module of the project", "All", "pub from rattlecraft.Geom use", "pub from rattlecraft.Geometry use", "import"),
    ("export of an unknown name", "All", "TILE_SIZE, abs_diff_bounded,", "TILE_SIZE, abs_diff_bound,", "import"),
    ("two exports with one name", "All", "    bayer_avg2_fits_bp, bayer_avg4_fits_bp, cmyk_black_key_full,", "    bayer_avg2_fits_bp, bayer_avg4_fits_bp, clamp_u8, cmyk_black_key_full,", "duplicate"),
    ("`pub mod` without a file", "Lib", "pub mod Geom\n", "pub mod Geom\npub mod Geom2\n", "import"),
    ("file that Lib does not list", "Lib", "pub mod Raster\n", "", "import"),
    ("import cycle", "Geom", "from std.Logic use ◌⊎◌\n", "from rattlecraft.All use linear_index_lt\nfrom std.Logic use ◌⊎◌\n", "import"),
    ("two definitions with one name", "Geom", "max_comm_nat", "min_comm_nat", "duplicate"),
    ("two arguments with one name", "Geom", "pub min_le_max : (a b : ℕ)", "pub min_le_max : (a a : ℕ)", "duplicate"),
    ("definition with too few arguments", "Geom", "min_le_max a b = omega", "min_le_max a = omega", "arity"),
    ("definition with too many arguments", "Geom", "min_le_max a b = omega", "min_le_max a b c = omega", "arity"),
    ("function with too few arguments", "Color", "blend_diff d d ≡ 0", "blend_diff d ≡ 0", "arity"),
    ("lemma with too few arguments", "Raster", "= linear_index_lt W H x y hx hy\n", "= linear_index_lt W H x y hx\n", "arity"),
    ("lemma with too many arguments", "Raster", "= linear_index_lt W H x y hx hy\n", "= linear_index_lt W H x y hx hy hy\n", "arity"),
    ("`omega` with two arguments", "Raster", "(omega (hmul, hstep), omega (hmul, hstep))", "(omega hmul hstep, omega (hmul, hstep))", "arity"),
    ("lemma arguments in the wrong order", "Raster", "= mul-le-mul_right 4 hlin in", "= mul-le-mul_right hlin 4 in", "type"),
    ("lemma with the wrong proof", "Raster", "= mul-le-mul hw hh in", "= mul-le-mul hh hw in", "type"),
    ("number in the place of a proof", "Geom", "= omega htx in", "= omega tx in", "type"),
    ("equation in the wrong direction", "Raster", "= sym (suc-mul y W) in", "= suc-mul y W in", "type"),
    ("`omega` without a needed fact", "Geom", "omega (f1, f2, f3)", "omega (f1, f2)", "step"),
    ("statement that is too strong", "Color", "lerp_u8 d s a ≤ 255\n", "lerp_u8 d s a ≤ 254\n", "step"),
    ("definition with a wrong constant", "Color", "lerp_u8 d s a = (s * a + d * (255 - a) + 127) / 255", "lerp_u8 d s a = (s * a + d * (255 - a) + 327) / 255", "step"),
    ("record field without a value", "All", "  p1_nearest = nearest_coord_in_bounds;\n", "", "arity"),
    ("record field that does not exist", "All", "  p1_nearest = nearest", "  p1_nearst = nearest", "name"),
    ("record field with two values", "All", "  p1_clamp = clamp_in_bounds;\n", "  p1_clamp = clamp_in_bounds;\n  p1_clamp = clamp_in_bounds;\n", "duplicate"),
    ("record field with the wrong theorem", "All", "p2_mul_comm = multiply_comm;", "p2_mul_comm = screen_comm;", "type"),
    ("record statement that differs from the theorem", "All", "pub p5_active : (a len : ℕ) → 0 < len →", "pub p5_active : (a len : ℕ) → 1 < len →", "type"),
    ("construct that the files do not use", "Geom", "", "\ndata Color : Type 0 where\n", "syntax"),
]


def replace_text(text: str, old: str, new: str) -> str:
    if old and old not in text:
        raise ProofError("self-test", f"the file does not have the text `{old.strip()}`")
    return text.replace(old, new) if old else text + new


def self_test(sources: dict[str, str], seed: int, deletions: int) -> list[str]:
    """Checks that the program rejects changed files. Returns the failures."""
    failures = []
    base = Project(sources)
    if base.errors:
        return ["the files have errors before the change"]
    for title, module, old, new, kind in TYPICAL_ERRORS:
        changed = {**sources, module: replace_text(sources[module], old, new)}
        kinds = [e.kind for _, e in Project(changed, base=base).errors]
        if kind not in kinds:
            failures.append(f"{title}: expected an error of the kind {kind}, found {kinds or 'no error'}")
    print(f"  {len(TYPICAL_ERRORS)} files with a typical error: {len(TYPICAL_ERRORS) - len(failures)} rejected with the correct kind of message")
    rng = random.Random(seed)
    names = sorted(n for n in sources if n != "Lib")
    accepted = []
    for _ in range(deletions):
        module = rng.choice(names)
        tokens, _ = tokenize(sources[module])
        t = rng.choice(tokens)
        lines = sources[module].split("\n")
        line = lines[t.line - 1]
        lines[t.line - 1] = (line[: t.col] + line[t.col + len(t.text) :]).rstrip()
        if not Project({**sources, module: "\n".join(lines)}, base=base).errors:
            accepted.append(f"{module}.antt:{t.line} without `{t.text}`")
    print(f"  {deletions} files without one random word or symbol: {deletions - len(accepted)} rejected")
    for a in accepted[:20]:
        print(f"    accepted: {a}")
    return failures


# ---------------------------------------------------------------------------
# Command line
# ---------------------------------------------------------------------------


def print_summary(project: Project, report: Report, numbers: bool) -> None:
    print("  file             definitions  theorems  omega  lemma  path  grind  (*)")
    total: Counter = Counter()
    for n in project.order():
        c = project.checkers[n]
        kinds = Counter(d.kind for d in c.module.decls)
        s = c.steps
        row = Counter(
            abbrev=kinds["abbrev"], theorem=kinds["theorem"], omega=s["omega"], lemma=s["lemma"],
            path=s["path"] + s["refl"], grind=s["grind"], open=s["grind, not derived"],
        )
        total += row
        cells = [row[k] for k in ("abbrev", "theorem", "omega", "lemma", "path", "grind", "open")]
        print("  {:<16} {:>11}  {:>8}  {:>5}  {:>5}  {:>4}  {:>5}  {:>3}".format(n, *cells))
    cells = [total[k] for k in ("abbrev", "theorem", "omega", "lemma", "path", "grind", "open")]
    print("  {:<16} {:>11}  {:>8}  {:>5}  {:>5}  {:>4}  {:>5}  {:>3}".format("total", *cells))
    print("  (*) `grind` steps that this program does not derive. Only the numbers test them here.")
    if not numbers:
        return
    results = report.results.values()
    print(f"  numbers: {len(results)} theorems, {sum(r.box + r.grid + r.random for r in results):,} samples, "
          f"{sum(r.satisfied for r in results):,} of them satisfy the hypotheses")
    copies = sum(r.has_copy for r in results)
    print(f"  copies: {copies} theorems and {report.definitions} definitions agree with their copies")
    if report.engine:
        found = [n for n, ok in report.engine.known.items() if ok]
        print(f"  engine: {len(found)} functions exist, {len(report.engine.waiting)} are not in this checkout")
        for n in sorted(report.engine.waiting):
            print(f"    not in this checkout: {n}")
        for n in sorted(report.engine.arrived):
            print(f"    now in this checkout. Connect it in the Rust test: {n}")


def print_table(project: Project, report: Report) -> None:
    """The new theorems as a Markdown table."""
    for n in project.order():
        module = project.modules[n]
        if not module.has_copies:
            continue
        print(f"\n### `{n}.antt`\n\n| Theorem | Samples | True hypotheses | Largest number | Engine |\n|---|---:|---:|---:|---|")
        for d in module.decls:
            r = report.results.get((n, d.name))
            if r:
                engine = ", ".join(f"`{x.lstrip('?')}`" + (" (other branch)" if x[0] == "?" else "") for x in Copy(d).engine)
                print(f"| `{d.name}` | {r.box + r.grid + r.random:,} | {r.satisfied:,} | {r.largest:,} | {engine or '—'} |")


def main() -> int:
    parser = argparse.ArgumentParser(description="Checks the AnTT files. This is not a proof check: only `antt check` can accept a proof.")
    parser.add_argument("directory", nargs="?", type=Path, default=SOURCES, help="directory with the .antt files (default: verification/src)")
    parser.add_argument("--syntax", action="store_true", help="only the checks of the syntax and the steps")
    parser.add_argument("--self-test", action="store_true", help="also check that changed files are rejected")
    parser.add_argument("--changes", action="store_true", help="also count the small changes of statements that the checks detect")
    parser.add_argument("--write-vectors", action="store_true", help="write verification/vectors.tsv")
    parser.add_argument("--table", action="store_true", help="print the new theorems as a Markdown table")
    parser.add_argument("--notes", action="store_true", help="print the hypotheses that a theorem does not seem to need")
    parser.add_argument("--samples", type=float, default=1, metavar="FACTOR", help="multiply the number of samples (default: 1)")
    parser.add_argument("--seed", type=int, default=1, help="seed of the random samples (default: 1)")
    args = parser.parse_args()

    start = time.time()
    print("This is not a proof check. Only `antt check` can accept a proof.")
    files = sorted(args.directory.glob("*.antt"))
    if not files:
        print(f"no .antt files in {args.directory}")
        return 1
    sources = {f.stem: f.read_text(encoding="utf-8") for f in files}
    project = Project(sources)
    report = Report(errors=list(project.errors))
    budget = Budget(int(30_000 * args.samples), int(15_000 * args.samples), int(3_000 * args.samples))
    own = args.directory.resolve() == SOURCES
    if not args.syntax:
        test_library(args.seed)
        check_numbers(project, budget, args.seed, report)
        rust_test = RUST_TEST.read_text(encoding="utf-8") if RUST_TEST.is_file() else None
        if own and not project.errors:
            check_engine(project, report, rust_test)
            current = VECTORS.read_text(encoding="utf-8") if VECTORS.is_file() else ""
            if LINKS.is_file():
                check_vectors(project, LINKS.read_text(encoding="utf-8"), current, rust_test, report)
            if args.write_vectors and report.vectors:
                VECTORS.write_text(report.vectors, encoding="utf-8")
                report.errors = [e for e in report.errors if e[0] != "vectors.tsv"]
                print(f"wrote {VECTORS.relative_to(ROOT)}")
    print_summary(project, report, not args.syntax)
    if args.notes:
        for r in report.results.values():
            for i in r.not_needed:
                print(f"  note: {r.module}.{r.name} is true for all samples without hypothesis {i + 1}")
        for n in project.order():
            for w in project.checkers[n].weak_steps:
                print(f"  note: {w} has a step that needs more than the basic arithmetic of this program")
    if args.table:
        print_table(project, report)
    if args.self_test:
        print("self-test")
        for f in self_test(sources, args.seed, 200):
            report.errors.append(("self-test", ProofError("self-test", f)))
    if args.changes and not report.errors:
        c = test_changes(project, Budget(2_000, 1_000, 200, 0), args.seed)
        print(f"changed statements: {c.total}, detected {c.total - len(c.missed)} "
              f"(proof steps {c.steps}, numbers {c.numbers}, copies {c.copies})")
        for m in c.missed:
            print(f"  not detected: {m}")
    for name, e in report.errors:
        place = name if name in ("self-test",) else f"{name}:{e.line}" if "." in name else f"{name}.antt:{e.line}"
        print(f"{place}: {e.kind}: {e.message}")
    print(f"{len(report.errors)} errors, {time.time() - start:.1f} s")
    return 1 if report.errors else 0


if __name__ == "__main__":
    sys.exit(main())
