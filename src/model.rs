//! Directory tree: a flat arena plus indices, avoiding Rc/RefCell and deep recursion.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub parent: Option<u32>,
    pub children: Vec<u32>,
    /// Files: their own size. Folders: the whole subtree (0 until the scan finishes)
    pub size: u64,
    /// Recursive file count
    pub files: u64,
    /// Recursive folder count
    pub dirs: u64,
    /// Errors hit while scanning (no permission, ...)
    pub errors: u32,
    /// Modified time (unix seconds, 0 = unknown)
    pub mtime: u64,
    pub is_dir: bool,
    /// Whether the subtree has been fully counted
    pub done: bool,
    /// Symlink / directory junction (not followed: avoids loops and double counting)
    pub link: bool,
    /// Size came straight from the cache (children not listed yet)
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

    /// Append a node under its parent and return its id
    pub fn push(&mut self, node: Node) -> u32 {
        let id = self.nodes.len() as u32;
        if let Some(p) = node.parent {
            self.nodes[p as usize].children.push(id);
        }
        self.nodes.push(node);
        id
    }

    /// Rebuild the full path from a node id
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
