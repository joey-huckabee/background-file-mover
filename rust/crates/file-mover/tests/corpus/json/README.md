# Authored adversarial JSON corpus (R11a)

Byte-exact inputs compiled into `tests/support/json_corpus.rs`; no download or new
crate. The `.bin` files are marked binary so checkout cannot normalize their bytes.
These are project-authored regressions, not a third-party conformance suite or fuzz
campaign. Never run them against operational services/state.

| Input | Adversarial property |
| --- | --- |
| deep-array.json | 256 nested arrays, beyond the default JSON recursion limit |
| deep-object.json | 256 nested objects |
| duplicate-known.json | Repeat an existing required field |
| duplicate-escaped.json | Escaped-equivalent duplicate `generator_id` key |
| huge-integer.json | Integer outside u64/i64 |
| huge-exponent.json | Nonrepresentable floating exponent |
| invalid-utf8.bin | Invalid UTF-8 inside a JSON string |
| surrogate-high.json | Unpaired leading surrogate escape |
| surrogate-low.json | Unpaired trailing surrogate escape |
| trailing-data.json | Complete object followed by another JSON value |
| bom-utf8.json | UTF-8 BOM before the document |
| bom-utf16.bin | UTF-16LE BOM/document rather than UTF-8 |
| unknown-field.json | Unknown field on a complete, otherwise valid object |
| oversize.json | Exactly 65,537 bytes, above producer and config byte limits |

`__BASE_FIELDS__` is a test-only literal placeholder replaced with the fields of
an actual valid producer/config fixture. The corresponding files are templates,
not standalone valid JSON. It lets duplicate-key, unknown-field, BOM and trailing-
data cases preserve all required fields and current scope identities. Other files
are passed byte-for-byte. No parser repair or input normalization is performed.

`JSON_CORPUS_PRIVATE_78` is a synthetic echo canary, never a real secret. The tests
also require fixed response fields/error categories, so inputs without the canary
cannot pass by leaking another input value. Bodies are deliberately malformed;
do not feed the corpus through a JSON formatter.
