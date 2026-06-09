# /proc 内存统计参考快照

旧版 StarryOS 目录布局下的参考实现，便于对照审查评测时的内存上报逻辑。

运行时代码以以下补丁文件为准：

- `patches/starryos-sg2002-dev/core/src/task/memstat.rs`
- `patches/starryos-sg2002-dev/api/src/vfs/proc.rs`

本目录中的 `proc.rs`、`stat.rs` 为历史路径快照，**不要**直接覆盖到当前内核树。
