//! Bytecode compiler and static validator for the Pandora DSP language.

use std::collections::HashMap;
use std::f64::consts::{E, PI, TAU};

use serde::{Deserialize, Serialize};

use crate::ast::*;
use crate::lexer::Span;

pub const MAX_SOURCE_BYTES: usize = 65_536;
pub const MAX_PARAMS: usize = 32;
pub const MAX_SCALARS: usize = 256;
pub const MAX_ARRAYS: usize = 64;
pub const MAX_ARRAY_ELEMENTS: usize = 524_288; // 4 MiB of f64 per instance
pub const MAX_BYTECODE_OPS: usize = 16_384;

/// Structured compile error returned to agents and UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileError {
    pub line: u32,
    pub col: u32,
    pub message: String,
    pub hint: Option<String>,
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}:{}: {}", self.line, self.col, self.message)?;
        if let Some(h) = &self.hint {
            write!(f, " (hint: {h})")?;
        }
        Ok(())
    }
}

impl std::error::Error for CompileError {}

/// Built-in math / DSP functions supported by the VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    // 0-arg
    Noise,
    // 1-arg
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Exp,
    Log,
    Log2,
    Log10,
    Sqrt,
    Abs,
    Floor,
    Ceil,
    Round,
    Fract,
    Sign,
    Db2Lin,
    Lin2Db,
    Mtof,
    Ftom,
    // 2-arg
    Min,
    Max,
    Pow,
    Atan2,
    Hypot,
    Mod,
    // 3-arg
    Clamp,
    Lerp,
    Smoothstep,
}

impl Builtin {
    fn lookup(name: &str) -> Option<(Self, usize)> {
        Some(match name {
            "noise" => (Self::Noise, 0),
            "sin" => (Self::Sin, 1),
            "cos" => (Self::Cos, 1),
            "tan" => (Self::Tan, 1),
            "asin" => (Self::Asin, 1),
            "acos" => (Self::Acos, 1),
            "atan" => (Self::Atan, 1),
            "sinh" => (Self::Sinh, 1),
            "cosh" => (Self::Cosh, 1),
            "tanh" => (Self::Tanh, 1),
            "exp" => (Self::Exp, 1),
            "log" => (Self::Log, 1),
            "log2" => (Self::Log2, 1),
            "log10" => (Self::Log10, 1),
            "sqrt" => (Self::Sqrt, 1),
            "abs" => (Self::Abs, 1),
            "floor" => (Self::Floor, 1),
            "ceil" => (Self::Ceil, 1),
            "round" => (Self::Round, 1),
            "fract" => (Self::Fract, 1),
            "sign" => (Self::Sign, 1),
            "db2lin" => (Self::Db2Lin, 1),
            "lin2db" => (Self::Lin2Db, 1),
            "mtof" => (Self::Mtof, 1),
            "ftom" => (Self::Ftom, 1),
            "min" => (Self::Min, 2),
            "max" => (Self::Max, 2),
            "pow" => (Self::Pow, 2),
            "atan2" => (Self::Atan2, 2),
            "hypot" => (Self::Hypot, 2),
            "mod" => (Self::Mod, 2),
            "clamp" => (Self::Clamp, 3),
            "lerp" => (Self::Lerp, 3),
            "smoothstep" => (Self::Smoothstep, 3),
            _ => return None,
        })
    }
}

/// Read-only runtime global ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalVar {
    SampleRate,
    TempoBpm,
    BlockSize,
    SampleIndex,
    TimeSec,
    OutL,
    OutR,
    Playing,
}

/// One VM bytecode instruction.
#[derive(Debug, Clone, Copy)]
pub enum Op {
    PushConst(f64),
    Pop,
    Dup,

    LoadLocal(u16),
    StoreLocal(u16),
    LoadParam(u16),
    LoadScalar(u16),
    StoreScalar(u16),
    LoadGlobal(GlobalVar),
    StoreOutL,
    StoreOutR,

    LoadArray(u16),   // pops idx, pushes arr[idx]
    StoreArray(u16),  // pops val, pops idx
    ArrayLen(u16),    // pushes len(arr)
    BufReadLerp(u16), // pops pos, pushes lerped arr[pos]
    DelayRead(u16),   // pops write_pos, pops delay_samples, pushes lerped read
    Fft(u16, u16),    // pops size, runs in-place FFT on (re_arr, im_arr)
    Ifft(u16, u16),   // pops size, runs in-place IFFT on (re_arr, im_arr)

    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    Not,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,

    CallBuiltin(Builtin),
    CallFn { addr: u32, arity: u16, locals: u16 },
    Return,

    Jump(u32),
    JumpIfFalse(u32),
}

#[derive(Debug, Clone, Copy)]
pub struct CompiledFn {
    pub addr: u32,
    pub arity: u16,
    pub locals: u16,
}

/// Compiled, immutable, thread-safe Pandora DSP program ready to instantiate in a VM.
#[derive(Debug, Clone)]
pub struct CompiledProgram {
    pub name: String,
    pub hash: u64,
    pub params: Vec<ParamDecl>,
    pub scalar_inits: Vec<f64>,
    pub array_sizes: Vec<usize>,
    pub ops: Vec<Op>,
    pub init_fn: Option<CompiledFn>,
    pub process_fn: CompiledFn,
    pub state_bytes: usize,
}

pub fn fnv1a_64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn compile_ast(src: &str, ast: &ProgramAst) -> Result<CompiledProgram, CompileError> {
    if ast.params.len() > MAX_PARAMS {
        return Err(CompileError {
            line: ast.params[MAX_PARAMS].span.line,
            col: ast.params[MAX_PARAMS].span.col,
            message: format!("too many parameters (max {MAX_PARAMS})"),
            hint: Some("combine related controls or keep <= 32 `param` declarations".into()),
        });
    }
    if ast.scalars.len() > MAX_SCALARS {
        return Err(CompileError {
            line: ast.scalars[MAX_SCALARS].span.line,
            col: ast.scalars[MAX_SCALARS].span.col,
            message: format!("too many scalar state variables (max {MAX_SCALARS})"),
            hint: Some("use a `state buf[N];` array instead of many individual scalars".into()),
        });
    }
    if ast.arrays.len() > MAX_ARRAYS {
        return Err(CompileError {
            line: ast.arrays[MAX_ARRAYS].span.line,
            col: ast.arrays[MAX_ARRAYS].span.col,
            message: format!("too many state arrays (max {MAX_ARRAYS})"),
            hint: None,
        });
    }

    let mut symbols: HashMap<String, TopSymbol> = HashMap::new();

    // Built-in constants
    symbols.insert("pi".into(), TopSymbol::Const(PI));
    symbols.insert("tau".into(), TopSymbol::Const(TAU));
    symbols.insert("e".into(), TopSymbol::Const(E));

    // Built-in runtime globals
    for (name, g) in [
        ("sample_rate", GlobalVar::SampleRate),
        ("tempo_bpm", GlobalVar::TempoBpm),
        ("block_size", GlobalVar::BlockSize),
        ("sample_index", GlobalVar::SampleIndex),
        ("time_sec", GlobalVar::TimeSec),
        ("out_l", GlobalVar::OutL),
        ("out_r", GlobalVar::OutR),
    ] {
        symbols.insert(name.into(), TopSymbol::Global(g));
    }

    // Params
    for (i, p) in ast.params.iter().enumerate() {
        if !p.min.is_finite() || !p.max.is_finite() || !p.default.is_finite() {
            return Err(CompileError {
                line: p.span.line,
                col: p.span.col,
                message: format!("param `{}` must have finite min, max, and default", p.id),
                hint: None,
            });
        }
        if p.min >= p.max {
            return Err(CompileError {
                line: p.span.line,
                col: p.span.col,
                message: format!(
                    "param `{}` has invalid range [{}..{}] (min must be < max)",
                    p.id, p.min, p.max
                ),
                hint: None,
            });
        }
        if p.default < p.min || p.default > p.max {
            return Err(CompileError {
                line: p.span.line,
                col: p.span.col,
                message: format!(
                    "param `{}` default {} is outside range [{}..{}]",
                    p.id, p.default, p.min, p.max
                ),
                hint: Some(format!("set default between {} and {}", p.min, p.max)),
            });
        }
        if symbols.contains_key(&p.id) {
            return Err(CompileError {
                line: p.span.line,
                col: p.span.col,
                message: format!("duplicate or reserved identifier `{}`", p.id),
                hint: None,
            });
        }
        symbols.insert(p.id.clone(), TopSymbol::Param(i as u16));
    }

    // Consts
    for c in &ast.consts {
        if symbols.contains_key(&c.name) {
            return Err(CompileError {
                line: c.span.line,
                col: c.span.col,
                message: format!("duplicate or reserved constant `{}`", c.name),
                hint: None,
            });
        }
        symbols.insert(c.name.clone(), TopSymbol::Const(c.value));
    }

    // Scalar state
    let mut scalar_inits = Vec::with_capacity(ast.scalars.len());
    for (i, s) in ast.scalars.iter().enumerate() {
        if symbols.contains_key(&s.name) {
            return Err(CompileError {
                line: s.span.line,
                col: s.span.col,
                message: format!("duplicate or reserved state variable `{}`", s.name),
                hint: None,
            });
        }
        symbols.insert(s.name.clone(), TopSymbol::Scalar(i as u16));
        scalar_inits.push(s.init);
    }

    // Array state
    let mut array_sizes = Vec::with_capacity(ast.arrays.len());
    let mut total_elements = 0usize;
    for (i, a) in ast.arrays.iter().enumerate() {
        if a.size == 0 {
            return Err(CompileError {
                line: a.span.line,
                col: a.span.col,
                message: format!("state array `{}` size must be >= 1", a.name),
                hint: None,
            });
        }
        total_elements = total_elements.saturating_add(a.size);
        if total_elements > MAX_ARRAY_ELEMENTS {
            return Err(CompileError {
                line: a.span.line,
                col: a.span.col,
                message: format!(
                    "total state array memory exceeds limit ({total_elements} > {MAX_ARRAY_ELEMENTS} floats)"
                ),
                hint: Some("reduce buffer sizes so total floats <= 524288 (~4 MiB)".into()),
            });
        }
        if symbols.contains_key(&a.name) {
            return Err(CompileError {
                line: a.span.line,
                col: a.span.col,
                message: format!("duplicate or reserved state array `{}`", a.name),
                hint: None,
            });
        }
        symbols.insert(a.name.clone(), TopSymbol::Array(i as u16));
        array_sizes.push(a.size);
    }

    // Added after user names: programs saved before `playing` existed may declare their own.
    symbols
        .entry("playing".into())
        .or_insert(TopSymbol::Global(GlobalVar::Playing));

    // Register user functions first (so functions can call each other, though we compile in order and patch calls)
    let mut fn_index: HashMap<String, usize> = HashMap::new();
    for (i, f) in ast.functions.iter().enumerate() {
        if fn_index.contains_key(&f.name) {
            return Err(CompileError {
                line: f.span.line,
                col: f.span.col,
                message: format!("duplicate function `{}`", f.name),
                hint: None,
            });
        }
        if Builtin::lookup(&f.name).is_some()
            || matches!(
                f.name.as_str(),
                "len" | "buf_read_lerp" | "delay_read" | "fft" | "ifft"
            )
        {
            return Err(CompileError {
                line: f.span.line,
                col: f.span.col,
                message: format!("cannot redefine built-in function `{}`", f.name),
                hint: None,
            });
        }
        fn_index.insert(f.name.clone(), i);
    }

    // Validate required `fn process(in_l, in_r)` and optional `fn init()`
    let Some(&proc_idx) = fn_index.get("process") else {
        return Err(CompileError {
            line: 1,
            col: 1,
            message: "missing required entry point `fn process(in_l, in_r) { ... }`".into(),
            hint: Some("define `fn process(in_l, in_r) { out_l = in_l; out_r = in_r; }`".into()),
        });
    };
    if ast.functions[proc_idx].params.len() != 2 {
        let f = &ast.functions[proc_idx];
        return Err(CompileError {
            line: f.span.line,
            col: f.span.col,
            message: format!(
                "`process` must take exactly 2 arguments `(in_l, in_r)`, found {}",
                f.params.len()
            ),
            hint: None,
        });
    }
    if let Some(&init_idx) = fn_index.get("init") {
        let f = &ast.functions[init_idx];
        if !f.params.is_empty() {
            return Err(CompileError {
                line: f.span.line,
                col: f.span.col,
                message: format!(
                    "`init` must take 0 arguments `fn init()`, found {}",
                    f.params.len()
                ),
                hint: None,
            });
        }
    }

    let mut compiler = Compiler {
        symbols: &symbols,
        fn_decls: &ast.functions,
        fn_index: &fn_index,
        ops: Vec::new(),
        compiled_fns: Vec::new(),
        call_patches: Vec::new(),
    };

    for f in &ast.functions {
        compiler.compile_fn(f)?;
    }

    // Patch all user-function calls with final addresses and local counts
    for (op_idx, target_fn_idx) in compiler.call_patches {
        let cf = &compiler.compiled_fns[target_fn_idx];
        compiler.ops[op_idx] = Op::CallFn {
            addr: cf.addr,
            arity: cf.arity,
            locals: cf.locals,
        };
    }

    if compiler.ops.len() > MAX_BYTECODE_OPS {
        return Err(CompileError {
            line: 1,
            col: 1,
            message: format!(
                "compiled program exceeds bytecode limit ({} > {MAX_BYTECODE_OPS} ops)",
                compiler.ops.len()
            ),
            hint: Some(
                "simplify the DSP graph or extract repeated logic into helper functions".into(),
            ),
        });
    }

    let process_fn = compiler.compiled_fns[proc_idx];
    let init_fn = fn_index.get("init").map(|&i| compiler.compiled_fns[i]);

    let state_bytes = (scalar_inits.len() + total_elements) * std::mem::size_of::<f64>();
    let name = ast
        .name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Pandora".to_string());

    Ok(CompiledProgram {
        name,
        hash: fnv1a_64(src),
        params: ast.params.clone(),
        scalar_inits,
        array_sizes,
        ops: compiler.ops,
        init_fn,
        process_fn,
        state_bytes,
    })
}

#[derive(Debug, Clone, Copy)]
enum TopSymbol {
    Const(f64),
    Param(u16),
    Scalar(u16),
    Array(u16),
    Global(GlobalVar),
}

struct LoopCtx {
    break_patches: Vec<usize>,
    continue_patches: Vec<usize>,
}

struct Compiler<'a> {
    symbols: &'a HashMap<String, TopSymbol>,
    fn_decls: &'a [FnDecl],
    fn_index: &'a HashMap<String, usize>,
    ops: Vec<Op>,
    compiled_fns: Vec<CompiledFn>,
    call_patches: Vec<(usize, usize)>,
}

impl<'a> Compiler<'a> {
    fn emit(&mut self, op: Op) -> usize {
        let idx = self.ops.len();
        self.ops.push(op);
        idx
    }

    fn compile_fn(&mut self, f: &FnDecl) -> Result<(), CompileError> {
        let addr = self.ops.len() as u32;
        let mut locals: HashMap<String, u16> = HashMap::new();
        for (i, p) in f.params.iter().enumerate() {
            if locals.insert(p.clone(), i as u16).is_some() {
                return Err(CompileError {
                    line: f.span.line,
                    col: f.span.col,
                    message: format!("duplicate parameter `{p}` in function `{}`", f.name),
                    hint: None,
                });
            }
        }
        let mut next_local = f.params.len() as u16;
        let mut loops = Vec::new();
        for stmt in &f.body {
            self.compile_stmt(stmt, &mut locals, &mut next_local, &mut loops)?;
        }
        // Implicit return 0.0
        self.emit(Op::PushConst(0.0));
        self.emit(Op::Return);

        self.compiled_fns.push(CompiledFn {
            addr,
            arity: f.params.len() as u16,
            locals: next_local,
        });
        Ok(())
    }

    fn compile_stmt(
        &mut self,
        stmt: &Stmt,
        locals: &mut HashMap<String, u16>,
        next_local: &mut u16,
        loops: &mut Vec<LoopCtx>,
    ) -> Result<(), CompileError> {
        match stmt {
            Stmt::Let { name, init, span } => {
                self.compile_expr(init, locals)?;
                let slot = if let Some(&existing) = locals.get(name) {
                    existing
                } else {
                    if *next_local >= 256 {
                        return Err(CompileError {
                            line: span.line,
                            col: span.col,
                            message: "too many local variables in one function (max 256)".into(),
                            hint: None,
                        });
                    }
                    let s = *next_local;
                    *next_local += 1;
                    locals.insert(name.clone(), s);
                    s
                };
                self.emit(Op::StoreLocal(slot));
                Ok(())
            }
            Stmt::Assign {
                name,
                op,
                value,
                span,
            } => {
                let is_compound = *op != AssignOp::Set;
                if let Some(&slot) = locals.get(name) {
                    if is_compound {
                        self.emit(Op::LoadLocal(slot));
                    }
                    self.compile_expr(value, locals)?;
                    self.emit_compound_op(*op);
                    self.emit(Op::StoreLocal(slot));
                    return Ok(());
                }
                match self.symbols.get(name) {
                    Some(TopSymbol::Scalar(idx)) => {
                        if is_compound {
                            self.emit(Op::LoadScalar(*idx));
                        }
                        self.compile_expr(value, locals)?;
                        self.emit_compound_op(*op);
                        self.emit(Op::StoreScalar(*idx));
                        Ok(())
                    }
                    Some(TopSymbol::Global(GlobalVar::OutL)) => {
                        if is_compound {
                            self.emit(Op::LoadGlobal(GlobalVar::OutL));
                        }
                        self.compile_expr(value, locals)?;
                        self.emit_compound_op(*op);
                        self.emit(Op::StoreOutL);
                        Ok(())
                    }
                    Some(TopSymbol::Global(GlobalVar::OutR)) => {
                        if is_compound {
                            self.emit(Op::LoadGlobal(GlobalVar::OutR));
                        }
                        self.compile_expr(value, locals)?;
                        self.emit_compound_op(*op);
                        self.emit(Op::StoreOutR);
                        Ok(())
                    }
                    Some(TopSymbol::Param(_)) => Err(CompileError {
                        line: span.line,
                        col: span.col,
                        message: format!("cannot assign to read-only parameter `{name}`"),
                        hint: Some("copy it into a `let` local variable if you want to modify it".into()),
                    }),
                    Some(TopSymbol::Global(_)) | Some(TopSymbol::Const(_)) => Err(CompileError {
                        line: span.line,
                        col: span.col,
                        message: format!("cannot assign to read-only built-in `{name}`"),
                        hint: None,
                    }),
                    Some(TopSymbol::Array(_)) => Err(CompileError {
                        line: span.line,
                        col: span.col,
                        message: format!("cannot assign directly to array `{name}` without an index"),
                        hint: Some(format!("use `{name}[i] = ...;`")),
                    }),
                    None => Err(CompileError {
                        line: span.line,
                        col: span.col,
                        message: format!("undefined variable `{name}`"),
                        hint: Some(format!(
                            "declare it with `let {name} = ...;` or persistent `state {name} = 0.0;`"
                        )),
                    }),
                }
            }
            Stmt::IndexAssign {
                array,
                index,
                op,
                value,
                span,
            } => {
                let arr_idx = self.resolve_array(array, *span)?;
                self.compile_expr(index, locals)?;
                if *op != AssignOp::Set {
                    self.emit(Op::Dup);
                    self.emit(Op::LoadArray(arr_idx));
                }
                self.compile_expr(value, locals)?;
                self.emit_compound_op(*op);
                self.emit(Op::StoreArray(arr_idx));
                Ok(())
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                self.compile_expr(cond, locals)?;
                let jfalse = self.emit(Op::JumpIfFalse(0));
                for s in then_body {
                    self.compile_stmt(s, locals, next_local, loops)?;
                }
                if else_body.is_empty() {
                    let end = self.ops.len() as u32;
                    self.ops[jfalse] = Op::JumpIfFalse(end);
                } else {
                    let jend = self.emit(Op::Jump(0));
                    let else_start = self.ops.len() as u32;
                    self.ops[jfalse] = Op::JumpIfFalse(else_start);
                    for s in else_body {
                        self.compile_stmt(s, locals, next_local, loops)?;
                    }
                    let end = self.ops.len() as u32;
                    self.ops[jend] = Op::Jump(end);
                }
                Ok(())
            }
            Stmt::While { cond, body, .. } => {
                let loop_start = self.ops.len() as u32;
                self.compile_expr(cond, locals)?;
                let jexit = self.emit(Op::JumpIfFalse(0));
                loops.push(LoopCtx {
                    break_patches: Vec::new(),
                    continue_patches: Vec::new(),
                });
                for s in body {
                    self.compile_stmt(s, locals, next_local, loops)?;
                }
                self.emit(Op::Jump(loop_start));
                let end = self.ops.len() as u32;
                self.ops[jexit] = Op::JumpIfFalse(end);
                let ctx = loops.pop().unwrap();
                for bp in ctx.break_patches {
                    self.ops[bp] = Op::Jump(end);
                }
                for cp in ctx.continue_patches {
                    self.ops[cp] = Op::Jump(loop_start);
                }
                Ok(())
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                if let Some(init_stmt) = init {
                    self.compile_stmt(init_stmt, locals, next_local, loops)?;
                }
                let cond_start = self.ops.len() as u32;
                let jexit = if let Some(c) = cond {
                    self.compile_expr(c, locals)?;
                    Some(self.emit(Op::JumpIfFalse(0)))
                } else {
                    None
                };
                loops.push(LoopCtx {
                    break_patches: Vec::new(),
                    continue_patches: Vec::new(),
                });
                for s in body {
                    self.compile_stmt(s, locals, next_local, loops)?;
                }
                let step_start = self.ops.len() as u32;
                if let Some(step_stmt) = step {
                    self.compile_stmt(step_stmt, locals, next_local, loops)?;
                }
                self.emit(Op::Jump(cond_start));
                let end = self.ops.len() as u32;
                if let Some(j) = jexit {
                    self.ops[j] = Op::JumpIfFalse(end);
                }
                let ctx = loops.pop().unwrap();
                for bp in ctx.break_patches {
                    self.ops[bp] = Op::Jump(end);
                }
                for cp in ctx.continue_patches {
                    self.ops[cp] = Op::Jump(step_start);
                }
                Ok(())
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.compile_expr(v, locals)?;
                } else {
                    self.emit(Op::PushConst(0.0));
                }
                self.emit(Op::Return);
                Ok(())
            }
            Stmt::Break { span } => {
                let Some(ctx) = loops.last_mut() else {
                    return Err(CompileError {
                        line: span.line,
                        col: span.col,
                        message: "`break` outside of a loop".into(),
                        hint: None,
                    });
                };
                let p = self.emit(Op::Jump(0));
                ctx.break_patches.push(p);
                Ok(())
            }
            Stmt::Continue { span } => {
                let Some(ctx) = loops.last_mut() else {
                    return Err(CompileError {
                        line: span.line,
                        col: span.col,
                        message: "`continue` outside of a loop".into(),
                        hint: None,
                    });
                };
                let p = self.emit(Op::Jump(0));
                ctx.continue_patches.push(p);
                Ok(())
            }
            Stmt::Expr { expr, .. } => {
                self.compile_expr(expr, locals)?;
                self.emit(Op::Pop);
                Ok(())
            }
        }
    }

    fn emit_compound_op(&mut self, op: AssignOp) {
        match op {
            AssignOp::Set => {}
            AssignOp::Add => {
                self.emit(Op::Add);
            }
            AssignOp::Sub => {
                self.emit(Op::Sub);
            }
            AssignOp::Mul => {
                self.emit(Op::Mul);
            }
            AssignOp::Div => {
                self.emit(Op::Div);
            }
        }
    }

    fn resolve_array(&self, name: &str, span: Span) -> Result<u16, CompileError> {
        match self.symbols.get(name) {
            Some(TopSymbol::Array(idx)) => Ok(*idx),
            _ => Err(CompileError {
                line: span.line,
                col: span.col,
                message: format!("`{name}` is not a declared `state` array"),
                hint: Some(format!(
                    "declare it at top level with `state {name}[1024];`"
                )),
            }),
        }
    }

    fn expect_array_arg(&self, expr: &Expr, fn_name: &str) -> Result<u16, CompileError> {
        match &expr.kind {
            ExprKind::Ident(name) => self.resolve_array(name, expr.span),
            _ => Err(CompileError {
                line: expr.span.line,
                col: expr.span.col,
                message: format!("`{fn_name}` expects a `state` array identifier"),
                hint: None,
            }),
        }
    }

    fn compile_expr(
        &mut self,
        expr: &Expr,
        locals: &HashMap<String, u16>,
    ) -> Result<(), CompileError> {
        match &expr.kind {
            ExprKind::Number(n) => {
                self.emit(Op::PushConst(*n));
                Ok(())
            }
            ExprKind::Ident(name) => {
                if let Some(&slot) = locals.get(name) {
                    self.emit(Op::LoadLocal(slot));
                    return Ok(());
                }
                match self.symbols.get(name) {
                    Some(TopSymbol::Const(v)) => {
                        self.emit(Op::PushConst(*v));
                        Ok(())
                    }
                    Some(TopSymbol::Param(idx)) => {
                        self.emit(Op::LoadParam(*idx));
                        Ok(())
                    }
                    Some(TopSymbol::Scalar(idx)) => {
                        self.emit(Op::LoadScalar(*idx));
                        Ok(())
                    }
                    Some(TopSymbol::Global(g)) => {
                        self.emit(Op::LoadGlobal(*g));
                        Ok(())
                    }
                    Some(TopSymbol::Array(_)) => Err(CompileError {
                        line: expr.span.line,
                        col: expr.span.col,
                        message: format!("array `{name}` must be indexed (`{name}[i]`) or passed to `len`/`delay_read`/`fft`"),
                        hint: None,
                    }),
                    None => Err(CompileError {
                        line: expr.span.line,
                        col: expr.span.col,
                        message: format!("undefined identifier `{name}`"),
                        hint: None,
                    }),
                }
            }
            ExprKind::Index { array, index } => {
                let arr_idx = self.resolve_array(array, expr.span)?;
                self.compile_expr(index, locals)?;
                self.emit(Op::LoadArray(arr_idx));
                Ok(())
            }
            ExprKind::Unary { op, operand } => {
                self.compile_expr(operand, locals)?;
                match op {
                    UnaryOp::Neg => {
                        self.emit(Op::Neg);
                    }
                    UnaryOp::Not => {
                        self.emit(Op::Not);
                    }
                }
                Ok(())
            }
            ExprKind::Binary { op, left, right } => {
                self.compile_expr(left, locals)?;
                self.compile_expr(right, locals)?;
                self.emit(match op {
                    BinOp::Add => Op::Add,
                    BinOp::Sub => Op::Sub,
                    BinOp::Mul => Op::Mul,
                    BinOp::Div => Op::Div,
                    BinOp::Rem => Op::Rem,
                    BinOp::Eq => Op::Eq,
                    BinOp::Ne => Op::Ne,
                    BinOp::Lt => Op::Lt,
                    BinOp::Le => Op::Le,
                    BinOp::Gt => Op::Gt,
                    BinOp::Ge => Op::Ge,
                    BinOp::And => Op::And,
                    BinOp::Or => Op::Or,
                });
                Ok(())
            }
            ExprKind::Call { callee, args } => {
                // Array / spectral special intrinsics
                match callee.as_str() {
                    "len" => {
                        if args.len() != 1 {
                            return Err(CompileError {
                                line: expr.span.line,
                                col: expr.span.col,
                                message: "`len(arr)` takes 1 argument".into(),
                                hint: None,
                            });
                        }
                        let a = self.expect_array_arg(&args[0], "len")?;
                        self.emit(Op::ArrayLen(a));
                        return Ok(());
                    }
                    "buf_read_lerp" => {
                        if args.len() != 2 {
                            return Err(CompileError {
                                line: expr.span.line,
                                col: expr.span.col,
                                message: "`buf_read_lerp(arr, pos)` takes 2 arguments".into(),
                                hint: None,
                            });
                        }
                        let a = self.expect_array_arg(&args[0], "buf_read_lerp")?;
                        self.compile_expr(&args[1], locals)?;
                        self.emit(Op::BufReadLerp(a));
                        return Ok(());
                    }
                    "delay_read" => {
                        if args.len() != 3 {
                            return Err(CompileError {
                                line: expr.span.line,
                                col: expr.span.col,
                                message:
                                    "`delay_read(arr, delay_samples, write_pos)` takes 3 arguments"
                                        .into(),
                                hint: None,
                            });
                        }
                        let a = self.expect_array_arg(&args[0], "delay_read")?;
                        self.compile_expr(&args[1], locals)?;
                        self.compile_expr(&args[2], locals)?;
                        self.emit(Op::DelayRead(a));
                        return Ok(());
                    }
                    "fft" | "ifft" => {
                        if args.len() != 3 {
                            return Err(CompileError {
                                line: expr.span.line,
                                col: expr.span.col,
                                message: format!(
                                    "`{callee}(re_buf, im_buf, size)` takes 3 arguments"
                                ),
                                hint: None,
                            });
                        }
                        let re = self.expect_array_arg(&args[0], callee)?;
                        let im = self.expect_array_arg(&args[1], callee)?;
                        if re == im {
                            return Err(CompileError {
                                line: expr.span.line,
                                col: expr.span.col,
                                message: format!("`{callee}` requires two distinct state arrays for real and imaginary parts"),
                                hint: None,
                            });
                        }
                        self.compile_expr(&args[2], locals)?;
                        self.emit(if callee == "fft" {
                            Op::Fft(re, im)
                        } else {
                            Op::Ifft(re, im)
                        });
                        // Push 0.0 as expression value
                        self.emit(Op::PushConst(0.0));
                        return Ok(());
                    }
                    _ => {}
                }

                // Built-in scalar math/DSP functions
                if let Some((b, arity)) = Builtin::lookup(callee) {
                    if args.len() != arity {
                        return Err(CompileError {
                            line: expr.span.line,
                            col: expr.span.col,
                            message: format!(
                                "built-in `{callee}` expects {arity} argument(s), got {}",
                                args.len()
                            ),
                            hint: None,
                        });
                    }
                    for a in args {
                        self.compile_expr(a, locals)?;
                    }
                    self.emit(Op::CallBuiltin(b));
                    return Ok(());
                }

                // User-defined function
                if let Some(&fidx) = self.fn_index.get(callee) {
                    let expected = self.fn_decls[fidx].params.len();
                    if args.len() != expected {
                        return Err(CompileError {
                            line: expr.span.line,
                            col: expr.span.col,
                            message: format!(
                                "function `{callee}` expects {expected} argument(s), got {}",
                                args.len()
                            ),
                            hint: None,
                        });
                    }
                    for a in args {
                        self.compile_expr(a, locals)?;
                    }
                    let patch_idx = self.emit(Op::CallFn {
                        addr: 0,
                        arity: expected as u16,
                        locals: 0,
                    });
                    self.call_patches.push((patch_idx, fidx));
                    return Ok(());
                }

                Err(CompileError {
                    line: expr.span.line,
                    col: expr.span.col,
                    message: format!("unknown function `{callee}`"),
                    hint: Some(
                        "available DSP built-ins: sin, cos, tanh, exp, log, sqrt, abs, clamp, lerp, min, max, pow, mod, db2lin, lin2db, mtof, ftom, noise, len, delay_read, buf_read_lerp, fft, ifft"
                            .into(),
                    ),
                })
            }
        }
    }
}
