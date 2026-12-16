use std::time::Instant;

use michi_rng::Pcg32;

use crate::ir::{eval_interp, gen_random_expr, BinOp, ExprIr};
use crate::mem::{jit_supported, ExecBuffer, JitMemError};
use crate::x64::X64Emitter;

pub struct CompiledExpr {
    buf: ExecBuffer,
    code_len: usize,
    spills: usize,
}

impl CompiledExpr {
    pub fn compile(expr: &ExprIr) -> Result<Self, JitMemError> {
        let (code, spills) = X64Emitter::compile_expr(expr);
        let code_len = code.len();
        let buf = ExecBuffer::from_code(&code)?;
        Ok(Self {
            buf,
            code_len,
            spills,
        })
    }

    pub fn call(&self, args: [i64; 4]) -> i64 {
        let f = self.buf.fn_at(0);
        f(args[0], args[1], args[2], args[3])
    }

    pub fn code_len(&self) -> usize {
        self.code_len
    }

    pub fn spills(&self) -> usize {
        self.spills
    }
}

pub struct JitSlab {
    buf: ExecBuffer,
    offsets: Vec<usize>,
    total_spills: usize,
}

impl JitSlab {
    pub fn compile_batch(exprs: &[ExprIr]) -> Result<Self, JitMemError> {
        let mut combined = Vec::with_capacity(exprs.len() * 96);
        let mut offsets = Vec::with_capacity(exprs.len());
        let mut total_spills = 0usize;
        for expr in exprs {
            while combined.len() % 16 != 0 {
                combined.push(0x90);
            }
            offsets.push(combined.len());
            let (code, spills) = X64Emitter::compile_expr(expr);
            total_spills += spills;
            combined.extend_from_slice(&code);
        }
        let buf = ExecBuffer::from_code(&combined)?;
        Ok(Self {
            buf,
            offsets,
            total_spills,
        })
    }

    pub fn call(&self, index: usize, args: [i64; 4]) -> i64 {
        let f = self.buf.fn_at(self.offsets[index]);
        f(args[0], args[1], args[2], args[3])
    }

    pub fn total_spills(&self) -> usize {
        self.total_spills
    }

    pub fn bytes(&self) -> usize {
        self.buf.size()
    }
}

pub struct JitSelftestReport {
    pub seed: u64,
    pub expressions_verified: usize,
    pub mismatches: usize,
    pub deep_spill_spills: usize,
    pub deep_spill_ok: bool,
    pub interp_us: u128,
    pub jit_us: u128,
    pub speedup_x: f64,
    pub jit_supported: bool,
}

impl JitSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.jit_supported
            && self.mismatches == 0
            && self.deep_spill_ok
            && self.deep_spill_spills > 0
            && self.expressions_verified > 0
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} exprs={} mismatches={} deep_spills={} deep_ok={} interp_us={} jit_us={} speedup={:.2}x wx_enforced=true\n",
            self.seed,
            self.expressions_verified,
            self.mismatches,
            self.deep_spill_spills,
            self.deep_spill_ok,
            self.interp_us,
            self.jit_us,
            self.speedup_x
        )
    }
}

fn build_deep_right_tree(depth: usize) -> ExprIr {
    if depth == 0 {
        ExprIr::Arg(0)
    } else {
        ExprIr::BinOp {
            op: BinOp::Add,
            lhs: Box::new(ExprIr::Arg((depth % 4) as u8)),
            rhs: Box::new(build_deep_right_tree(depth - 1)),
        }
    }
}

pub fn selftest_jit(seed: u64, expr_count: usize) -> Result<JitSelftestReport, JitMemError> {
    let mut rng = Pcg32::new(seed, 0x4a49_545f_5836_3431);
    let mut mismatches = 0usize;
    let chunk_size = 2000usize;
    let mut done = 0usize;

    while done < expr_count {
        let take = (expr_count - done).min(chunk_size);
        let mut exprs = Vec::with_capacity(take);
        for _ in 0..take {
            let depth = 1 + (rng.below(4) as usize);
            exprs.push(gen_random_expr(&mut rng, depth));
        }
        let slab = JitSlab::compile_batch(&exprs)?;
        for (i, expr) in exprs.iter().enumerate() {
            let args = [
                (rng.below(201) as i64) - 100,
                (rng.below(201) as i64) - 100,
                (rng.below(201) as i64) - 100,
                (rng.below(201) as i64) - 100,
            ];
            let expected = eval_interp(expr, args);
            let actual = slab.call(i, args);
            if expected != actual {
                mismatches += 1;
            }
        }
        done += take;
    }

    let deep_expr = build_deep_right_tree(14);
    let compiled_deep = CompiledExpr::compile(&deep_expr)?;
    let deep_args = [3, 5, 7, 11];
    let deep_spill_ok = compiled_deep.call(deep_args) == eval_interp(&deep_expr, deep_args);
    let deep_spill_spills = compiled_deep.spills();

    let hot_expr = ExprIr::If {
        cond: Box::new(ExprIr::BinOp {
            op: BinOp::Gt,
            lhs: Box::new(ExprIr::BinOp {
                op: BinOp::Mul,
                lhs: Box::new(ExprIr::Arg(0)),
                rhs: Box::new(ExprIr::Arg(1)),
            }),
            rhs: Box::new(ExprIr::Const(100)),
        }),
        then_br: Box::new(ExprIr::BinOp {
            op: BinOp::Add,
            lhs: Box::new(ExprIr::BinOp {
                op: BinOp::Sub,
                lhs: Box::new(ExprIr::Arg(2)),
                rhs: Box::new(ExprIr::Arg(3)),
            }),
            rhs: Box::new(ExprIr::Const(42)),
        }),
        else_br: Box::new(ExprIr::BinOp {
            op: BinOp::Mul,
            lhs: Box::new(ExprIr::Arg(0)),
            rhs: Box::new(ExprIr::Arg(2)),
        }),
    };
    let compiled_hot = CompiledExpr::compile(&hot_expr)?;

    let bench_iters = 200_000i64;
    let t_interp = Instant::now();
    let mut acc_i = 0i64;
    for i in 0..bench_iters {
        acc_i = acc_i.wrapping_add(eval_interp(&hot_expr, [i, i + 1, i + 2, i + 3]));
    }
    let interp_us = t_interp.elapsed().as_micros().max(1);

    let t_jit = Instant::now();
    let mut acc_j = 0i64;
    let f = compiled_hot.buf.fn_at(0);
    for i in 0..bench_iters {
        acc_j = acc_j.wrapping_add(f(i, i + 1, i + 2, i + 3));
    }
    let jit_us = t_jit.elapsed().as_micros().max(1);
    if acc_i != acc_j {
        mismatches += 1;
    }

    let speedup_x = (interp_us as f64) / (jit_us as f64);

    Ok(JitSelftestReport {
        seed,
        expressions_verified: expr_count,
        mismatches,
        deep_spill_spills,
        deep_spill_ok,
        interp_us,
        jit_us,
        speedup_x,
        jit_supported: jit_supported(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jit_matches_interpreter_on_ten_thousand_random_expressions_and_spills() {
        let report = selftest_jit(42, 10_000).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
