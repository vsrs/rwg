---
title: Entities
description: Character references in rwg - where they are decoded, the numeric forms, and the 171 supported named entities.
---

rwg decodes character references in text between tags, in attribute values (quoted and bare), in `<textarea>`, and in markup assigned to `innerHTML`. Raw-text elements (`<script>`, `<style>`) and script-set values (`textContent`, `value`, `setAttribute`) are **not** decoded - same as in a browser. On serialization, text escapes `&`, `<`, `>` and attributes escape `&`, `"`.

For example, assigning `el.innerHTML = "&amp;"` gives the element one character of text, `&`. Assigning `el.textContent = "&amp;"` preserves all five characters.

## Numeric references

- `&#N;` - decimal, e.g. `&#8595;` is a down arrow.
- `&#xH;` / `&#XH;` - hexadecimal, e.g. `&#x2193;`.

A code that is not a Unicode scalar value (surrogates, above U+10FFFF, overflow) is left in the text as-is.

## Named entities (171)

A curated subset of the HTML5 list: markup, spaces, punctuation, currencies, arrows, Greek letters, basic math, and a few symbols. Names are **case-sensitive**: `&larr;` and `&lArr;` are different entities.

### Markup

| Entity | Char | Code |
|---|---|---|
| `&amp;` | `&` | U+0026 |
| `&lt;` | `<` | U+003C |
| `&gt;` | `>` | U+003E |
| `&quot;` | `"` | U+0022 |
| `&apos;` | `'` | U+0027 |

### Spaces and invisible

| Entity | Char | Code |
|---|---|---|
| `&nbsp;` | no-break space | U+00A0 |
| `&ensp;` | en space | U+2002 |
| `&emsp;` | em space | U+2003 |
| `&thinsp;` | thin space | U+2009 |
| `&zwnj;` | zero width non-joiner | U+200C |
| `&zwj;` | zero width joiner | U+200D |
| `&shy;` | soft hyphen | U+00AD |

### Punctuation

| Entity | Char | Code |
|---|---|---|
| `&hellip;` | ... | U+2026 |
| `&mdash;` | -- | U+2014 |
| `&ndash;` | - | U+2013 |
| `&lsquo;` | ' | U+2018 |
| `&rsquo;` | ' | U+2019 |
| `&sbquo;` | , | U+201A |
| `&ldquo;` | " | U+201C |
| `&rdquo;` | " | U+201D |
| `&bdquo;` | ,, | U+201E |
| `&laquo;` | << | U+00AB |
| `&raquo;` | >> | U+00BB |
| `&lsaquo;` | < | U+2039 |
| `&rsaquo;` | > | U+203A |
| `&middot;` | . | U+00B7 |
| `&bull;` | * | U+2022 |
| `&dagger;` | + | U+2020 |
| `&Dagger;` | ++ | U+2021 |
| `&para;` | pilcrow | U+00B6 |
| `&sect;` | section | U+00A7 |
| `&permil;` | per mille | U+2030 |
| `&prime;` | prime | U+2032 |
| `&Prime;` | double prime | U+2033 |
| `&oline;` | overline | U+203E |
| `&iexcl;` | inverted ! | U+00A1 |
| `&iquest;` | inverted ? | U+00BF |

### Signs and currencies

| Entity | Char | Code |
|---|---|---|
| `&copy;` | (c) | U+00A9 |
| `&reg;` | (r) | U+00AE |
| `&trade;` | TM | U+2122 |
| `&deg;` | degree | U+00B0 |
| `&euro;` | EUR | U+20AC |
| `&pound;` | GBP | U+00A3 |
| `&cent;` | cent | U+00A2 |
| `&yen;` | JPY | U+00A5 |
| `&curren;` | currency | U+00A4 |
| `&micro;` | micro | U+00B5 |

### Arrows

| Entity | Char | Code |
|---|---|---|
| `&larr;` | left | U+2190 |
| `&uarr;` | up | U+2191 |
| `&rarr;` | right | U+2192 |
| `&darr;` | down | U+2193 |
| `&harr;` | left-right | U+2194 |
| `&varr;` | up-down | U+2195 |
| `&crarr;` | carriage return | U+21B5 |
| `&lArr;` | double left | U+21D0 |
| `&uArr;` | double up | U+21D1 |
| `&rArr;` | double right | U+21D2 |
| `&dArr;` | double down | U+21D3 |
| `&hArr;` | double left-right | U+21D4 |

### Greek letters

| Entity | Char | Code |
|---|---|---|
| `&Alpha;` `&alpha;` | A a | U+0391 U+03B1 |
| `&Beta;` `&beta;` | B b | U+0392 U+03B2 |
| `&Gamma;` `&gamma;` | G g | U+0393 U+03B3 |
| `&Delta;` `&delta;` | D d | U+0394 U+03B4 |
| `&Epsilon;` `&epsilon;` | E e | U+0395 U+03B5 |
| `&Zeta;` `&zeta;` | Z z | U+0396 U+03B6 |
| `&Eta;` `&eta;` | E e | U+0397 U+03B7 |
| `&Theta;` `&theta;` | Th th | U+0398 U+03B8 |
| `&Iota;` `&iota;` | I i | U+0399 U+03B9 |
| `&Kappa;` `&kappa;` | K k | U+039A U+03BA |
| `&Lambda;` `&lambda;` | L l | U+039B U+03BB |
| `&Mu;` `&mu;` | M m | U+039C U+03BC |
| `&Nu;` `&nu;` | N n | U+039D U+03BD |
| `&Xi;` `&xi;` | X x | U+039E U+03BE |
| `&Omicron;` `&omicron;` | O o | U+039F U+03BF |
| `&Pi;` `&pi;` | P p | U+03A0 U+03C0 |
| `&Rho;` `&rho;` | R r | U+03A1 U+03C1 |
| `&Sigma;` `&sigma;` | S s | U+03A3 U+03C3 |
| `&sigmaf;` | final s | U+03C2 |
| `&Tau;` `&tau;` | T t | U+03A4 U+03C4 |
| `&Upsilon;` `&upsilon;` | U u | U+03A5 U+03C5 |
| `&Phi;` `&phi;` | Ph ph | U+03A6 U+03C6 |
| `&Chi;` `&chi;` | Ch ch | U+03A7 U+03C7 |
| `&Psi;` `&psi;` | Ps ps | U+03A8 U+03C8 |
| `&Omega;` `&omega;` | O o | U+03A9 U+03C9 |

### Math

| Entity | Char | Code |
|---|---|---|
| `&times;` | x | U+00D7 |
| `&divide;` | / | U+00F7 |
| `&plusmn;` | +- | U+00B1 |
| `&minus;` | - | U+2212 |
| `&le;` | <= | U+2264 |
| `&ge;` | >= | U+2265 |
| `&ne;` | != | U+2260 |
| `&equiv;` | identical | U+2261 |
| `&asymp;` | approx | U+2248 |
| `&sim;` | tilde | U+223C |
| `&cong;` | congruent | U+2245 |
| `&prop;` | proportional | U+221D |
| `&infin;` | infinity | U+221E |
| `&sum;` | sum | U+2211 |
| `&prod;` | product | U+220F |
| `&radic;` | root | U+221A |
| `&part;` | partial | U+2202 |
| `&int;` | integral | U+222B |
| `&nabla;` | nabla | U+2207 |
| `&isin;` | in | U+2208 |
| `&notin;` | not in | U+2209 |
| `&ni;` | contains | U+220B |
| `&sub;` | subset | U+2282 |
| `&sup;` | superset | U+2283 |
| `&sube;` | subset or equal | U+2286 |
| `&supe;` | superset or equal | U+2287 |
| `&cap;` | intersection | U+2229 |
| `&cup;` | union | U+222A |
| `&and;` | and | U+2227 |
| `&or;` | or | U+2228 |
| `&not;` | not | U+00AC |
| `&forall;` | for all | U+2200 |
| `&exist;` | exists | U+2203 |
| `&empty;` | empty set | U+2205 |
| `&ang;` | angle | U+2220 |
| `&perp;` | perpendicular | U+22A5 |
| `&there4;` | therefore | U+2234 |
| `&sdot;` | dot | U+22C5 |
| `&lowast;` | asterisk | U+2217 |
| `&oplus;` | circled plus | U+2295 |
| `&otimes;` | circled times | U+2297 |
| `&lceil;` | left ceiling | U+2308 |
| `&rceil;` | right ceiling | U+2309 |
| `&lfloor;` | left floor | U+230A |
| `&rfloor;` | right floor | U+230B |
| `&lang;` | left angle | U+27E8 |
| `&rang;` | right angle | U+27E9 |
| `&frac12;` | 1/2 | U+00BD |
| `&frac14;` | 1/4 | U+00BC |
| `&frac34;` | 3/4 | U+00BE |
| `&sup1;` | superscript 1 | U+00B9 |
| `&sup2;` | superscript 2 | U+00B2 |
| `&sup3;` | superscript 3 | U+00B3 |
| `&frasl;` | fraction slash | U+2044 |

### Symbols

| Entity | Char | Code |
|---|---|---|
| `&check;` | check | U+2713 |
| `&cross;` | cross | U+2717 |
| `&star;` | star | U+2606 |
| `&starf;` | filled star | U+2605 |
| `&hearts;` | hearts | U+2665 |
| `&spades;` | spades | U+2660 |
| `&clubs;` | clubs | U+2663 |
| `&diams;` | diamonds | U+2666 |
| `&loz;` | lozenge | U+25CA |

## Not supported

- **The other ~2000 HTML5 named entities** (accented Latin letters like `&eacute;`, `&ohm;`, `&bigstar;`, most of math): such an entity **stays in the text literally**. Write the character itself (files are UTF-8) or a numeric reference (`&#xE9;`).
- **Other letter cases.** `&AMP;` / `&Amp;` do not decode (HTML5 allows `&AMP;`).
- **Missing semicolon.** `&copy 2026` stays as-is; HTML5 tolerates a missing `;` for some legacy names.
- **Long names.** A name over 32 bytes is not looked up at all.

## Other differences from HTML5

- `&#0;` yields U+0000, not U+FFFD.
- `&#128;`...`&#159;` yield C1 control characters, not the windows-1252 punctuation: `&#150;` is U+0096, not an en dash.
- A `+` before the number is accepted: `&#+65;` is `A` (Rust's number parsing; not HTML5).
