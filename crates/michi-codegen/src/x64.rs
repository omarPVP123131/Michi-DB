use crate::ir::{BinOp, ExprIr};

pub const RAX: u8 = 0;
pub const RCX: u8 = 1;
pub const RDX: u8 = 2;
pub const RBP: u8 = 5;
pub const RSI: u8 = 6;
pub const RDI: u8 = 7;
pub const R8: u8 = 8;
pub const R9: u8 = 9;
pub const R10: u8 = 10;
pub const R11: u8 = 11;

const ALLOCATABLE: [u8; 6] = [RAX, RCX, RDX, R8, R9, R10];

#[inline]
fn rex(w: bool, r: u8, b: u8) -> u8 {
    0x40 | (if w { 8 } else { 0 }) | ((r >> 3) << 2) | (b >> 3)
}

#[inline]
fn modrm(mode: u8, reg: u8, rm: u8) -> u8 {
    (mode << 6) | ((reg & 7) << 3) | (rm & 7)
}

pub struct X64Emitter {
    code: Vec<u8>,
    spills: usize,
}

impl X64Emitter {
    pub fn new() -> Self {
        Self {
            code: Vec::with_capacity(128),
            spills: 0,
        }
    }

    pub fn code(&self) -> &[u8] {
        &self.code
    }

    pub fn into_code(self) -> Vec<u8> {
        self.code
    }

    pub fn spills(&self) -> usize {
        self.spills
    }

    pub fn push_reg(&mut self, reg: u8) {
        if reg >= 8 {
            self.code.push(0x41);
        }
        self.code.push(0x50 + (reg & 7));
    }

    pub fn pop_reg(&mut self, reg: u8) {
        if reg >= 8 {
            self.code.push(0x41);
        }
        self.code.push(0x58 + (reg & 7));
    }

    pub fn mov_reg_reg(&mut self, dst: u8, src: u8) {
        if dst == src {
            return;
        }
        self.code
            .extend_from_slice(&[rex(true, src, dst), 0x89, modrm(3, src, dst)]);
    }

    pub fn mov_imm64(&mut self, dst: u8, imm: i64) {
        self.code.push(rex(true, 0, dst));
        self.code.push(0xb8 + (dst & 7));
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    pub fn store_rbp_disp8(&mut self, disp: i8, src: u8) {
        self.code.extend_from_slice(&[
            rex(true, src, RBP),
            0x89,
            modrm(1, src, RBP),
            disp as u8,
        ]);
    }

    pub fn load_rbp_disp8(&mut self, dst: u8, disp: i8) {
        self.code.extend_from_slice(&[
            rex(true, dst, RBP),
            0x8b,
            modrm(1, dst, RBP),
            disp as u8,
        ]);
    }

    pub fn add_rr(&mut self, dst: u8, src: u8) {
        self.code
            .extend_from_slice(&[rex(true, src, dst), 0x01, modrm(3, src, dst)]);
    }

    pub fn sub_rr(&mut self, dst: u8, src: u8) {
        self.code
            .extend_from_slice(&[rex(true, src, dst), 0x29, modrm(3, src, dst)]);
    }

    pub fn imul_rr(&mut self, dst: u8, src: u8) {
        self.code
            .extend_from_slice(&[rex(true, dst, src), 0x0f, 0xaf, modrm(3, dst, src)]);
    }

    pub fn cmp_rr(&mut self, lhs: u8, rhs: u8) {
        self.code
            .extend_from_slice(&[rex(true, rhs, lhs), 0x39, modrm(3, rhs, lhs)]);
    }

    pub fn test_rr(&mut self, reg: u8) {
        self.code
            .extend_from_slice(&[rex(true, reg, reg), 0x85, modrm(3, reg, reg)]);
    }

    pub fn setcc_to_reg(&mut self, dst: u8, cc_opcode: u8) {
        self.code.extend_from_slice(&[0x41, 0x0f, cc_opcode, 0xc3]);
        self.code
            .extend_from_slice(&[rex(true, dst, R11), 0x0f, 0xb6, modrm(3, dst, R11)]);
    }

    pub fn emit_jz_placeholder(&mut self) -> usize {
        self.code.extend_from_slice(&[0x0f, 0x84, 0, 0, 0, 0]);
        self.code.len() - 4
    }

    pub fn emit_jmp_placeholder(&mut self) -> usize {
        self.code.extend_from_slice(&[0xe9, 0, 0, 0, 0]);
        self.code.len() - 4
    }

    pub fn patch_rel32(&mut self, patch_pos: usize) {
        let next_ip = patch_pos + 4;
        let rel = (self.code.len() as isize - next_ip as isize) as i32;
        self.code[patch_pos..patch_pos + 4].copy_from_slice(&rel.to_le_bytes());
    }

    pub fn emit_prologue(&mut self) {
        self.code.push(0x55);
        self.code.extend_from_slice(&[0x48, 0x89, 0xe5]);
        self.code.extend_from_slice(&[0x48, 0x83, 0xec, 0x20]);
        self.store_rbp_disp8(-8, RDI);
        self.store_rbp_disp8(-16, RSI);
        self.store_rbp_disp8(-24, RDX);
        self.store_rbp_disp8(-32, RCX);
    }

    pub fn emit_epilogue(&mut self) {
        self.code.extend_from_slice(&[0x48, 0x89, 0xec]);
        self.code.push(0x5d);
        self.code.push(0xc3);
    }

    fn alloc_free_reg(in_use: u16) -> Option<u8> {
        for &r in &ALLOCATABLE {
            if (in_use & (1u16 << r)) == 0 {
                return Some(r);
            }
        }
        None
    }

    fn emit_binop(&mut self, op: BinOp, dst: u8, rhs: u8) {
        match op {
            BinOp::Add => self.add_rr(dst, rhs),
            BinOp::Sub => self.sub_rr(dst, rhs),
            BinOp::Mul => self.imul_rr(dst, rhs),
            BinOp::Eq => {
                self.cmp_rr(dst, rhs);
                self.setcc_to_reg(dst, 0x94);
            }
            BinOp::Neq => {
                self.cmp_rr(dst, rhs);
                self.setcc_to_reg(dst, 0x95);
            }
            BinOp::Lt => {
                self.cmp_rr(dst, rhs);
                self.setcc_to_reg(dst, 0x9c);
            }
            BinOp::Le => {
                self.cmp_rr(dst, rhs);
                self.setcc_to_reg(dst, 0x9e);
            }
            BinOp::Gt => {
                self.cmp_rr(dst, rhs);
                self.setcc_to_reg(dst, 0x9f);
            }
            BinOp::Ge => {
                self.cmp_rr(dst, rhs);
                self.setcc_to_reg(dst, 0x9d);
            }
        }
    }

    fn compile_into(&mut self, expr: &ExprIr, dst: u8, in_use: u16) {
        match expr {
            ExprIr::Const(v) => self.mov_imm64(dst, *v),
            ExprIr::Arg(idx) => {
                let disp = -8 * ((*idx as i8).min(3) + 1);
                self.load_rbp_disp8(dst, disp);
            }
            ExprIr::BinOp { op, lhs, rhs } => {
                self.compile_into(lhs, dst, in_use);
                let busy = in_use | (1u16 << dst);
                if let Some(tmp) = Self::alloc_free_reg(busy) {
                    self.compile_into(rhs, tmp, busy | (1u16 << tmp));
                    self.emit_binop(*op, dst, tmp);
                } else {
                    self.spills += 1;
                    self.push_reg(dst);
                    self.compile_into(rhs, dst, in_use);
                    self.mov_reg_reg(R11, dst);
                    self.pop_reg(dst);
                    self.emit_binop(*op, dst, R11);
                }
            }
            ExprIr::If {
                cond,
                then_br,
                else_br,
            } => {
                self.compile_into(cond, dst, in_use);
                self.test_rr(dst);
                let jz_patch = self.emit_jz_placeholder();
                self.compile_into(then_br, dst, in_use);
                let jmp_patch = self.emit_jmp_placeholder();
                self.patch_rel32(jz_patch);
                self.compile_into(else_br, dst, in_use);
                self.patch_rel32(jmp_patch);
            }
        }
    }

    pub fn compile_expr(expr: &ExprIr) -> (Vec<u8>, usize) {
        let mut emitter = X64Emitter::new();
        emitter.emit_prologue();
        emitter.compile_into(expr, RAX, 1u16 << RAX);
        emitter.emit_epilogue();
        let spills = emitter.spills();
        (emitter.into_code(), spills)
    }
}

impl Default for X64Emitter {
    fn default() -> Self {
        Self::new()
    }
}

pub fn disasm_hex(code: &[u8]) -> String {
    let mut out = String::with_capacity(code.len() * 3);
    for (i, &b) in code.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{:02x}", b));
    }
    out
}
