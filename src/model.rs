//! 目录树数据结构：用扁平 arena + 索引表示整棵树，避免 Rc/RefCell 与深递归。

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub parent: Option<u32>,
    pub children: Vec<u32>,
    /// 文件为自身大小；目录为整棵子树累计（扫描完成前为 0）
    pub size: u64,
    /// 目录内（递归）文件数
    pub files: u64,
    /// 目录内（递归）子目录数
    pub dirs: u64,
    /// 扫描中遇到的错误数（无权限等）
    pub errors: u32,
    /// 修改时间（Unix 秒，0 表示未知）
    pub mtime: u64,
    pub is_dir: bool,
    /// 子树是否已统计完成
    pub done: bool,
    /// 符号链接 / 目录联接（不跟进去，避免死循环与重复计算）
    pub link: bool,
    /// 体积直接取自缓存（子项还没展开）
    pub cached: bool,
}

impl Node {
    pub fn new(name: String, parent: Option<u32>, is_dir: bool) -> Self {
        Self {
            name,
            parent,
            children: Vec::new(),
            size: 0,
            files: 0,
            dirs: 0,
            errors: 0,
            mtime: 0,
            is_dir,
            done: !is_dir,
            link: false,
            cached: false,
        }
    }

    pub fn is_pending_dir(&self) -> bool {
        self.is_dir && !self.done
    }
}

pub struct Tree {
    pub nodes: Vec<Node>,
}

impl Tree {
    pub fn new() -> Self {
        Self { nodes: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn get(&self, id: u32) -> &Node {
        &self.nodes[id as usize]
    }

    /// 追加节点并挂到父节点上，返回其 id
    pub fn push(&mut self, node: Node) -> u32 {
        let id = self.nodes.len() as u32;
        if let Some(p) = node.parent {
            self.nodes[p as usize].children.push(id);
        }
        self.nodes.push(node);
        id
    }

    /// 由节点 id 还原完整路径
    pub fn path_of(&self, mut id: u32) -> PathBuf {
        let mut parts: Vec<&str> = Vec::new();
        loop {
            let n = &self.nodes[id as usize];
            match n.parent {
                None => {
                    let mut p = PathBuf::from(&n.name);
                    for part in parts.iter().rev() {
                        p.push(part);
                    }
                    return p;
                }
                Some(pid) => {
                    parts.push(&n.name);
                    id = pid;
                }
            }
        }
    }
}
