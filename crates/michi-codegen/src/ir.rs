use michi_rng::Pcg32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprIr {
    Const(i64),
    Arg(u8),
    BinOp {
        op: BinOp,
        lhs: Box<ExprIr>,
        rhs: Box<ExprIr>,
    },
    If {
        cond: Box<ExprIr>,
        then_br: Box<ExprIr>,
        else_br: Box<ExprIr>,
    },
}

pub fn eval_interp(expr: &ExprIr, args: [i64; 4]) -> i64 {
    match expr {
        ExprIr::Const(v) => *v,
        ExprIr::Arg(i) => args[(*i as usize).min(3)],
        ExprIr::BinOp { op, lhs, rhs } => {
            let l = eval_interp(lhs, args);
            let r = eval_interp(rhs, args);
            match op {
                BinOp::Add => l.wrapping_add(r),
                BinOp::Sub => l.wrapping_sub(r),
                BinOp::Mul => l.wrapping_mul(r),
                BinOp::Eq => (l == r) as i64,
                BinOp::Neq => (l != r) as i64,
                BinOp::Lt => (l < r) as i64,
                BinOp::Le => (l <= r) as i64,
                BinOp::Gt => (l > r) as i64,
                BinOp::Ge => (l >= r) as i64,
            }
        }
        ExprIr::If {
            cond,
            then_br,
            else_br,
        } => {
            if eval_interp(cond, args) != 0 {
                eval_interp(then_br, args)
            } else {
                eval_interp(else_br, args)
            }
        }
    }
}

pub fn gen_random_expr(rng: &mut Pcg32, max_depth: usize) -> ExprIr {
    if max_depth == 0 || rng.below(4) == 0 {
        if rng.below(2) == 0 {
            ExprIr::Arg(rng.below(4) as u8)
        } else {
            let imm = (rng.below(201) as i64) - 100;
            ExprIr::Const(imm)
        }
    } else if rng.below(6) == 0 {
        ExprIr::If {
            cond: Box::new(gen_random_expr(rng, max_depth - 1)),
            then_br: Box::new(gen_random_expr(rng, max_depth - 1)),
            else_br: Box::new(gen_random_expr(rng, max_depth - 1)),
        }
    } else {
        let op = match rng.below(9) {
            0 => BinOp::Add,
            1 => BinOp::Sub,
            2 => BinOp::Mul,
            3 => BinOp::Eq,
            4 => BinOp::Neq,
            5 => BinOp::Lt,
            6 => BinOp::Le,
            7 => BinOp::Gt,
            _ => BinOp::Ge,
        };
        ExprIr::BinOp {
            op,
            lhs: Box::new(gen_random_expr(rng, max_depth - 1)),
            rhs: Box::new(gen_random_expr(rng, max_depth - 1)),
        }
    }
}
