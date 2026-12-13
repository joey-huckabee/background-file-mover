# Authored adversarial JSON corpus (R11a)

These 14 byte/template inputs are compiled into `tests/support/json_corpus.rs`.
No download or new crate; `.bin` inputs are binary in .gitattributes. Project-
authored controls are not third-party conformance or a fuzz campaign.

| Input | Fault insertion into an otherwise valid document |
| --- | --- |
| deep-array.json | Replace producer files / config generator_id with 256 nested arrays |
| deep-object.json | Replace the same fields with 256 nested objects |
| duplicate-known.json | Append a second generator_id after all valid base fields |
| duplicate-escaped.json | Append escaped-equivalent generat\u006fr_id |
| huge-integer.json | 18446744073709551616: config max_retained_bytes numeric overflow; producer expected_sizes_bytes decimal-string overflow |
| huge-exponent.json | 1e999999: config max_retained_bytes nonrepresentable JSON exponent; producer expected_sizes_bytes noncanonical decimal string |
| invalid-utf8.bin | Replace generator_id with a string containing invalid UTF-8 |
| surrogate-high.json | Replace generator_id with an unpaired leading surrogate string |
| surrogate-low.json | Replace generator_id with an unpaired trailing surrogate string |
| trailing-data.json | Append another value after the complete valid object |
| bom-utf8.json | Prefix the complete valid document with a UTF-8 BOM |
| bom-utf16.bin | Encode the complete valid document as UTF-16LE with BOM |
| unknown-field.json | Append an unknown field to the complete valid object |
| oversize.json | Pad the valid object internally with whitespace beyond both byte limits |

`documents()` preserves every other base field. Field-value fixtures replace just
one real field. Numeric fixtures replace a real retention integer in config; the
producer has no JSON-number fields, so they replace the single file's canonical
expected-size string instead. Their positive controls use value 1 / decimal "1".
Other field controls restore the original valid field. Root templates replace
`__BASE_FIELDS__` with the actual fixture fields, including scope identities.
The UTF-16 template is expanded before encoding; it never reaches the decoder as
an incomplete placeholder document. The oversize template itself is 65,537 bytes;
expanded input is larger. Removing its padding yields the compact valid control.

Every case has explicit expected producer code and config category, and a
per-case accepted positive decoder control. Typed config rejects nested array/map
values at the string type boundary; it does not test recursion-depth traversal.
See docs/JSON-CORPUS-TIER.md for the exact coverage matrix and limits.

JSON_CORPUS_PRIVATE_78 is a synthetic echo canary, not a real secret. Fixed error
codes/categories also prevent inputs without that canary from leaking a value.
Never format/normalize these intentionally malformed fixtures or run them against
operational state.
