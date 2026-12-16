# OpenCC s2twp dictionaries

Text dumps of the dictionaries that the engine's OpenCC (PyPI `opencc` 1.4.2,
the version pinned in `engine/uv.lock`) uses for `s2twp`, so cloud
transcripts are converted exactly like local ones (`src/textnorm.rs`).

Generated with OpenCC's own tool from the engine environment:

```
opencc_dict -i <share/opencc>/<Name>.ocd2 -o <Name>.txt -f ocd2 -t text
```

for CJK_Compatibility_Ideographs, STPhrases,
STPhrases_GeneratedFromRegionalPhrases, STCharacters, TWPhrases,
TWVariantsPhrases and TWVariants. Regenerate them when the engine's OpenCC
version changes; `textnorm::tests::matches_python_opencc` checks the result
against Python.

OpenCC and its dictionaries are licensed under the Apache License 2.0
(https://github.com/BYVoid/OpenCC).
