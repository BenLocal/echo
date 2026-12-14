# AGENTS.md

> `CLAUDE.md` 软链到此；细化模块与记忆按需读取，勿手改下方脚本索引标记间内容。

## 改动与验证
- 默认简体中文；最小精确改动，破坏性 git / 文件操作须经授权。
- 改动后跑对应编译/测试并用真实输出验证；能落成类型、lint 或测试的规则不留成文字。
- 接续无上文任务先走 `/agents-dot-md:recall`；同错纠正 ≥ 2 次走 `/agents-dot-md:reflect`；超预算或定期清理走 `/agents-dot-md:reflect-audit`。

## 记忆记录（Memory）
`docs/memory/*.md` 为**纯 Markdown** 避坑记忆区：只记测试和代码旁注释替代不了的外部黑盒怪癖与未修雷区（修完测死即删，单文件 ≤ 10 KB / 30 条）。和记忆服务的分工：仓库共有事实写这里，个人偏好与本机环境写记忆服务，不双写；细则见 `references/memory.md`，增删后跑 agents-dot-md skill 的 `scripts/reindex.py <仓库根>`。

## 📇 项目 Skill 索引（脚本生成）
<!-- SKILLS:START -->
- （仓库内暂无 SKILL.md）
<!-- SKILLS:END -->

## 📂 模块文档索引（脚本生成）
<!-- MODULES:START -->
- （暂无模块，按需新建）
<!-- MODULES:END -->

## 🧠 记忆索引（脚本生成）
<!-- MEMORY:START -->
- （暂无记忆条目，排查后按 AGENTS.md《记忆记录》的约定追加）
<!-- MEMORY:END -->
