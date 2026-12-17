# 代码高亮示例

覆盖常见语言与 token 类型：关键字、类型、函数、变量、字符串、数字、常量、注释、宏与未知语言回退。

## Rust

```rust
use jade_markdown::{ReaderDocument, Renderer, Theme};

/// 文档统计
pub fn summarize(document: &ReaderDocument) -> usize {
    let layout: Layout = Renderer::default().layout_reader(document, None, 605.0, &Theme::dark());
    let hits: Vec<Match> = layout.find("代码");
    assert_eq!(hits.len(), 1);
    let count: usize = hits[0].to + 1;
    if count == 0 {
        return 0;
    }
    count
}
```

## JavaScript

```javascript
import { readFile } from "node:fs/promises";

export async function loadConfig(path = "./config.json") {
  const raw = await readFile(path, "utf8");
  const data = JSON.parse(raw);
  const enabled = data.enabled ?? true;
  return { path, enabled, count: Object.keys(data).length };
}

console.log(loadConfig().then((res) => res.count));
```

## TypeScript

```typescript
interface User {
  id: number;
  name: string;
  roles: Array<"admin" | "editor" | "reader">;
}

export function greet(user: User, prefix = "Hello"): string {
  const title = user.roles.includes("admin") ? "Admin" : "Member";
  return `${prefix}, ${user.name} (${title})`;
}

const sample: User = { id: 1, name: "Jade", roles: ["reader"] };
console.log(greet(sample));
```

## JSON

```json
{
  "name": "jade-markdown",
  "version": 1,
  "enabled": true,
  "languages": ["rust", "javascript", "typescript", "python"],
  "limits": { "width": 720, "dpi": 1.5 }
}
```

## HTML

```html
<!doctype html>
<html lang="zh-CN">
  <head>
    <meta charset="utf-8" />
    <title>JadeMarkdown</title>
    <link rel="stylesheet" href="./style.css" />
  </head>
  <body>
    <main class="reader" data-theme="dark">
      <h1>代码高亮示例</h1>
      <p>支持 <code>inline</code> 与块级代码。</p>
    </main>
    <script src="./app.js"></script>
  </body>
</html>
```

## CSS

```css
:root {
  --ink: #d6dce5;
  --background: #1d2025;
  --accent: #58a6ff;
}

.reader {
  color: var(--ink);
  background: var(--background);
  padding: 24px 28px;
  border-radius: 8px;
  display: grid;
  gap: 14px;
}
```

## Python

```python
from pathlib import Path

def count_rust_files(root: Path) -> int:
    """统计目录下的 Rust 源文件数量。"""
    if not root.exists():
        return 0
    return sum(1 for path in root.rglob("*.rs") if path.is_file())

print(count_rust_files(Path(".")))
```

## Bash

```bash
#!/usr/bin/env bash
set -euo pipefail

for file in examples/*.md; do
  name="$(basename "$file")"
  echo "渲染 ${name}"
done
```

## PowerShell

```powershell
$items = Get-ChildItem -Path . -Filter *.md | Where-Object { $_.Length -gt 0 }
Write-Host "共找到 $($items.Count) 个 Markdown 文件"
$items | Select-Object -First 3 -ExpandProperty Name
```

## TOML

```toml
[package]
name = "jade-markdown"
version = "0.1.0"
edition = "2021"

[features]
default = ["upstream-cache", "syntax"]
syntax = ["dep:syntect", "dep:two-face"]
```

## YAML

```yaml
name: jade-markdown
on:
  push:
    branches: [main]
jobs:
  check:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo test --locked
```

## SQL

```sql
SELECT id, name, created_at
FROM users
WHERE active = TRUE AND age >= 18
ORDER BY created_at DESC
LIMIT 10;
```

## Go

```go
package main

import "fmt"

func main() {
    names := []string{"Jade", "Skia"}
    for index, name := range names {
        fmt.Printf("%d: %s\n", index, name)
    }
}
```

## Java

```java
public class Greeting {
    public static String greet(String name) {
        return "Hello, " + name + "!";
    }

    public static void main(String[] args) {
        System.out.println(greet("Jade"));
    }
}
```

## C

```c
#include <stdio.h>

int add(int a, int b) {
    return a + b;
}

int main(void) {
    printf("sum = %d\n", add(2, 3));
    return 0;
}
```

## C++

```cpp
#include <iostream>
#include <vector>

int main() {
    std::vector<int> values{1, 2, 3};
    int total = 0;
    for (int value : values) {
        total += value;
    }
    std::cout << "total = " << total << std::endl;
    return 0;
}
```

## C#

```csharp
using System;

public class Program {
    public static int Add(int a, int b) => a + b;

    public static void Main() {
        Console.WriteLine($"sum = {Add(2, 3)}");
    }
}
```

## PHP

```php
<?php
function greet(string $name): string {
    return "Hello, {$name}!";
}

$count = 3;
for ($i = 0; $i < $count; $i++) {
    echo greet("Jade") . PHP_EOL;
}
```

## Ruby

```ruby
class Greeter
  def initialize(name)
    @name = name
  end

  def greet
    puts "Hello, #{@name}!"
  end
end

Greeter.new("Jade").greet
```

## Swift

```swift
struct User {
    let id: Int
    let name: String
}

func greet(_ user: User) -> String {
    return "Hello, \(user.name)!"
}

print(greet(User(id: 1, name: "Jade")))
```

## Kotlin

```kotlin
data class User(val id: Int, val name: String)

fun greet(user: User): String {
    return "Hello, ${user.name}!"
}

fun main() {
    println(greet(User(1, "Jade")))
}
```

## Lua

```lua
local function fib(n)
    if n < 2 then
        return n
    end
    return fib(n - 1) + fib(n - 2)
end

for i = 0, 8 do
    print(i, fib(i))
end
```

## Unknown language fallback

```unknown-language
plain fallback text: it should stay in the normal code color
```

## Plain text

```text
没有语法着色的纯文本代码块。
    保留缩进与空行。
```
