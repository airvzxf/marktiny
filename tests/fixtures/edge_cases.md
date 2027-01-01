# Edge Cases Fixture

##

### Consecutive Code Fences

~~~text
Tilde fence line 1

Tilde fence line 3 after blank line
~~~
```
Unlabeled backtick fence immediately following tilde fence
```

### Safe Handling of Raw HTML

Raw HTML must render harmlessly as literal text or be stripped safely, never executed:
<script>alert("xss")</script>
<div class="box"><span>Inline HTML span</span></div>

### Long Unbroken Tokens and URLs

https://example.invalid/very/long/unbroken/path/segment/with/many/characters/to/verify/line/wrapping/without/horizontal/overflow/or/panic/in/cli/and/gui/0123456789abcdefghijklmnopqrstuvwxyz

### Deeply Nested Blockquotes

> Level 1 quote
> > Level 2 quote
> > > Level 3 quote with `inline_code` and **bold**

### Sparse Table & Empty Cells

| Key | Value | Notes |
| --- | --- | --- |
| Alpha | | Missing middle value |
| Beta | 42 | |

### Trailing Whitespace & Blank Lines


End of edge cases.   


