# logfilter

原生窗口的日志搜索、过滤工具。过滤方式参考 [vscode-filter-lines](https://github.com/earshinov/vscode-filter-lines)：按字符串或正则保留、排除行，并可以带上前后文。

大文件在内存里按行建立索引，过滤在 Rust 里完成。窗口只绘制当前看得见的行，不会把整份文本交给浏览器。

正则使用 [Rust `regex`](https://docs.rs/regex) 语法，一次只匹配一行。

## 打开窗口

```powershell
cargo run --release
```

或直接运行 `target\release\logfilter.exe`。不带参数时打开窗口。可以用「打开文件」，也可以把日志拖进窗口。查找框留空时显示全部行。

勾选「正则」后，若还没手动改过「区分大小写」，会改为区分大小写。字面量搜索默认不区分。排除模式的前后文围绕留下来的行。

## 构建

安装稳定版 Rust 后：

```powershell
cargo build --release
```

可执行文件在 `target\release\logfilter.exe`。

## 命令行

带上查找内容时仍走命令行，适合脚本和不需要界面的大文件。

```text
logfilter [OPTIONS] <PATTERN> [FILE]...
```

省略文件，或把文件写成 `-`，则从标准输入读取。没有任何行被保留时退出码为 1，参数或正则错误时为 2。

```powershell
logfilter ERROR app.log
logfilter -n -C 2 "connection refused" app.log
logfilter -e -v "^\s*DEBUG" app.log
logfilter -e -A 20 "ERROR|FATAL" app.log
Get-Content app.log | logfilter -i timeout
logfilter -c ERROR a.log b.log
```

## 选项

| 选项 | 作用 |
| --- | --- |
| `-e, --regex` | 把 PATTERN 当作正则。默认按字面量匹配，`.`、`*` 等不会变成通配符 |
| `-v, --invert` | 排除命中的行 |
| `-i, --ignore-case` | 忽略大小写 |
| `-s, --case-sensitive` | 区分大小写 |
| `-n, --line-number` | 输出原始行号，从 1 开始，宽度至少 5 |
| `-C, --context <N>` | 前后各保留 N 行。也可以写成 `before:after`，例如 `-C 2:5` |
| `-B, --before-context <N>` | 只保留前面的 N 行，覆盖 `-C` 的前侧 |
| `-A, --after-context <N>` | 只保留后面的 N 行，覆盖 `-C` 的后侧 |
| `--indent-context` | 每个命中单独成块，上下文缩进在命中行下方 |
| `--indent <N>` | 缩进空格数，默认 4 |
| `--separator <TEXT>` | 两组不相邻的结果之间打印分隔符 |
| `-c, --count` | 只统计保留行数量，不输出内容 |
| `-o, --output <FILE>` | 写入文件 |

字面量搜索默认忽略大小写，正则默认区分大小写。这和 Filter Lines 的 `caseSensitiveStringSearch = false`、`caseSensitiveRegexSearch = true` 一致。

## 上下文怎么展开

默认是平铺模式，重叠的上下文会合并，同一行只出现一次：

```text
1
2
2
2
3
```

`-v` 的上下文围绕**留下来的行**，不是围绕被排除的行。例如删掉含 `2` 或 `3` 的行、再各带 1 行上下文时，紧挨着保留行的 `2` 仍会留下来。

`--indent-context` 则不合并。每个命中先原样输出，再把窗口（含命中行自己）缩进打印一次。日志里需要单独查看某一条周围的原文时可以用它。没有上下文时这个开关不起作用。

多个文件时，每一行前面会加上文件名。单个文件或标准输入不加。

