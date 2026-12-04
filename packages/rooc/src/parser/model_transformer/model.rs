use crate::domain_declaration::{Variable, format_domain};
use crate::math::{BinOp, OperandShape, OperandSide, UnOp};
use crate::math::{Comparison, OptimizationType, SosKind};
use crate::parser::il::PreExp;
use crate::parser::il::sos_constraint::write_sos_body;
use crate::parser::il::{PreConstraint, PreObjective, PreSosConstraint, PreSosMembers};
use crate::parser::model_transformer::transform_error::TransformError;
use crate::parser::model_transformer::transformer_context::{DomainVariable, TransformerContext};
use crate::parser::pre_model::{PreModel, PreStatement};
use crate::parser::recursive_set_resolver::recursive_set_resolver;
#[allow(unused_imports)]
use crate::prelude::*;
use crate::primitives::Constant;
use crate::runtime_builtin::{RoocFunction, make_std, make_std_constants};
use crate::traits::{ToLatex, escape_latex};
use crate::type_checker::type_checker_context::FunctionContext;
use crate::utils::InputSpan;
use crate::{primitives::Primitive, utils::Spanned};
use core::fmt;
use indexmap::{IndexMap, IndexSet};
use serde::Serialize;

/// Represents a mathematical expression in the optimization model.
///
/// This enum defines the possible forms an expression can take, including:
/// - Numeric literals
/// - Variables
/// - Absolute value expressions
/// - Min/max of multiple expressions
/// - Binary operations (add, subtract, multiply, divide)
/// - Unary operations (negation)
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "value")]
pub enum Exp {
    /// A numeric literal value
    Number(f64),
    /// A named variable
    Variable(String),
    /// Absolute value of an expression
    Abs(Box<Exp>),
    /// Minimum of multiple expressions
    Min(Vec<Exp>),
    /// Maximum of multiple expressions
    Max(Vec<Exp>),
    /// Logic conjunction of multiple expressions
    And(Vec<Exp>),
    /// Logic disjunction of multiple expressions
    Or(Vec<Exp>),
    /// Logic negation of an expression
    Not(Box<Exp>),
    /// Logic exclusive disjunction between two expressions
    Xor(Box<Exp>, Box<Exp>),
    /// Logic implication between two expressions
    Implies(Box<Exp>, Box<Exp>),
    /// Logic biconditional between two expressions
    Iff(Box<Exp>, Box<Exp>),
    /// Binary operation between two expressions
    BinOp(BinOp, Box<Exp>, Box<Exp>),
    /// Unary operation on an expression
    UnOp(UnOp, Box<Exp>),
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
pub const IExp: &'static str = r#"
export type SerializedBinOp = { type: keyof typeof BinOp }
export type SerializedUnOp = { type: keyof typeof UnOp }
export type SerializedExp = {
    type: "Number",
    value: number
} | {
    type: "Variable",
    value: string
} | {
    type: "Abs",
    value: SerializedExp
} | {
    type: "Min",
    value: SerializedExp[]
} | {
    type: "Max",
    value: SerializedExp[]
} | {
    type: "And",
    value: SerializedExp[]
} | {
    type: "Or",
    value: SerializedExp[]
} | {
    type: "Not",
    value: SerializedExp
} | {
    type: "Xor",
    value: [SerializedExp, SerializedExp]
} | {
    type: "Implies",
    value: [SerializedExp, SerializedExp]
} | {
    type: "Iff",
    value: [SerializedExp, SerializedExp]
} | {
    type: "BinOp",
    value: [SerializedBinOp, SerializedExp, SerializedExp]
} | {
    type: "UnOp",
    value: [SerializedUnOp, SerializedExp]
}
"#;

impl Exp {
    /// Creates a new binary operation expression.
    ///
    /// # Arguments
    /// * `op` - The binary operator
    /// * `lhs` - Left-hand side expression
    /// * `rhs` - Right-hand side expression
    ///
    /// # Returns
    /// A boxed binary operation expression
    pub fn make_binop(op: BinOp, lhs: Exp, rhs: Exp) -> Box<Self> {
        Exp::BinOp(op, lhs.to_box(), rhs.to_box()).to_box()
    }

    /// Converts an expression into a boxed expression.
    pub fn to_box(self) -> Box<Exp> {
        Box::new(self)
    }

    /// Converts a pre-expression into an expression.
    ///
    /// # Arguments
    /// * `pre_exp` - The pre-expression to convert
    /// * `context` - Transformer context containing variable information
    /// * `fn_context` - Function context containing function definitions
    ///
    /// # Returns
    /// The converted expression or a transform error
    pub fn from_pre_exp(
        pre_exp: &PreExp,
        context: &mut TransformerContext,
        fn_context: &FunctionContext,
    ) -> Result<Self, TransformError> {
        pre_exp.into_exp(context, fn_context)
    }

    /// Simplifies the expression by applying algebraic rules.
    ///
    /// Performs simplifications like:
    /// - Evaluating constant expressions
    /// - Removing identity operations (x + 0, x * 1)
    /// - Simplifying operations with zero
    ///
    /// # Returns
    /// A new simplified expression
    pub fn simplify(&self) -> Exp {
        //implement the simplify function by using e-graphs egg
        match self {
            Exp::BinOp(op, lhs, rhs) => {
                let lhs = lhs.simplify();
                let rhs = rhs.simplify();
                match op {
                    BinOp::Add => match (lhs, rhs) {
                        (Exp::Number(lhs), Exp::Number(rhs)) => Exp::Number(lhs + rhs),
                        (Exp::Number(0.0), rhs) => rhs,
                        (lhs, Exp::Number(0.0)) => lhs,
                        (lhs, rhs) => Exp::BinOp(BinOp::Add, lhs.to_box(), rhs.to_box()),
                    },
                    BinOp::Sub => match (lhs, rhs) {
                        (Exp::Number(lhs), Exp::Number(rhs)) => Exp::Number(lhs - rhs),
                        (lhs, Exp::Number(0.0)) => lhs,
                        (lhs, rhs) => Exp::BinOp(BinOp::Sub, lhs.to_box(), rhs.to_box()),
                    },
                    BinOp::Mul => match (lhs, rhs) {
                        (Exp::Number(lhs), Exp::Number(rhs)) => Exp::Number(lhs * rhs),
                        (Exp::Number(0.0), _) | (_, Exp::Number(0.0)) => Exp::Number(0.0),
                        (Exp::Number(1.0), rhs) => rhs,
                        (lhs, Exp::Number(1.0)) => lhs,
                        (lhs, rhs) => Exp::BinOp(BinOp::Mul, lhs.to_box(), rhs.to_box()),
                    },
                    BinOp::Div => match (lhs, rhs) {
                        (Exp::Number(lhs), Exp::Number(rhs)) => {
                            if rhs == 0.0 {
                                Exp::BinOp(
                                    BinOp::Div,
                                    Exp::Number(lhs).to_box(),
                                    Exp::Number(rhs).to_box(),
                                )
                            } else {
                                Exp::Number(lhs / rhs)
                            }
                        }
                        (lhs, Exp::Number(1.0)) => lhs,
                        // Keep zero numerators and divisors visible so
                        // variable denominators and division by zero are still
                        // diagnosed by the linearizer.
                        (lhs, rhs) => Exp::BinOp(BinOp::Div, lhs.to_box(), rhs.to_box()),
                    },
                    // Logic operators are normalized into structural variants.
                    BinOp::And => Exp::And(vec![lhs, rhs]).simplify(),
                    BinOp::Or => Exp::Or(vec![lhs, rhs]).simplify(),
                    BinOp::Xor => Exp::Xor(lhs.to_box(), rhs.to_box()).simplify(),
                    BinOp::Implies => Exp::Implies(lhs.to_box(), rhs.to_box()).simplify(),
                    BinOp::Iff => Exp::Iff(lhs.to_box(), rhs.to_box()).simplify(),
                }
            }
            Exp::UnOp(op, exp) => {
                let exp = exp.simplify();
                match op {
                    UnOp::Neg => match exp {
                        Exp::Number(value) => Exp::Number(-value),
                        _ => Exp::UnOp(UnOp::Neg, exp.to_box()),
                    },
                    //normalized into the structural logic variant
                    UnOp::Not => match exp {
                        Exp::Number(value) => Exp::Number(logic_number(!num_truthy(value))),
                        exp => Exp::Not(exp.to_box()),
                    },
                }
            }
            Exp::Abs(exp) => {
                //if the inner expression is a number, return its absolute value
                let exp = exp.simplify();
                match exp {
                    Exp::Number(value) => Exp::Number(value.abs()),
                    exp => Exp::Abs(exp.to_box()),
                }
            }
            Exp::And(exps) => simplify_logic_nary(exps, true),
            Exp::Or(exps) => simplify_logic_nary(exps, false),
            Exp::Not(exp) => {
                let exp = exp.simplify();
                match exp {
                    Exp::Number(value) => Exp::Number(logic_number(!num_truthy(value))),
                    exp => Exp::Not(exp.to_box()),
                }
            }
            Exp::Xor(lhs, rhs) => {
                let lhs = lhs.simplify();
                let rhs = rhs.simplify();
                match (lhs, rhs) {
                    (Exp::Number(a), Exp::Number(b)) => {
                        Exp::Number(logic_number(num_truthy(a) != num_truthy(b)))
                    }
                    (lhs, rhs) => {
                        Exp::Xor(logic_operand(lhs).to_box(), logic_operand(rhs).to_box())
                    }
                }
            }
            Exp::Implies(lhs, rhs) => {
                let lhs = lhs.simplify();
                let rhs = rhs.simplify();
                match (lhs, rhs) {
                    (Exp::Number(a), Exp::Number(b)) => {
                        Exp::Number(logic_number(!num_truthy(a) || num_truthy(b)))
                    }
                    (lhs, rhs) => {
                        Exp::Implies(logic_operand(lhs).to_box(), logic_operand(rhs).to_box())
                    }
                }
            }
            Exp::Iff(lhs, rhs) => {
                let lhs = lhs.simplify();
                let rhs = rhs.simplify();
                match (lhs, rhs) {
                    (Exp::Number(a), Exp::Number(b)) => {
                        Exp::Number(logic_number(num_truthy(a) == num_truthy(b)))
                    }
                    (lhs, rhs) => {
                        Exp::Iff(logic_operand(lhs).to_box(), logic_operand(rhs).to_box())
                    }
                }
            }
            Exp::Max(exps) => {
                if exps.is_empty() {
                    return Exp::Max(vec![]);
                }
                //if they are all numbers, return the max
                let nums = exps
                    .iter()
                    .map(|exp| {
                        let exp = exp.simplify();
                        if let Exp::Number(value) = exp {
                            Some(value)
                        } else {
                            None
                        }
                    })
                    .collect::<Option<Vec<f64>>>();
                match nums {
                    Some(nums) => {
                        Exp::Number(nums.iter().cloned().fold(f64::NEG_INFINITY, f64::max))
                    }
                    None => Exp::Max(exps.iter().map(|exp| exp.simplify()).collect::<Vec<_>>()),
                }
            }
            Exp::Min(exps) => {
                if exps.is_empty() {
                    return Exp::Min(vec![]);
                }
                //if they are all numbers, return the min
                let nums = exps
                    .iter()
                    .map(|exp| {
                        let exp = exp.simplify();
                        if let Exp::Number(value) = exp {
                            Some(value)
                        } else {
                            None
                        }
                    })
                    .collect::<Option<Vec<f64>>>();
                match nums {
                    Some(nums) => Exp::Number(nums.iter().cloned().fold(f64::INFINITY, f64::min)),
                    None => Exp::Min(exps.iter().map(|exp| exp.simplify()).collect::<Vec<_>>()),
                }
            }
            exp => exp.clone(),
        }
    }

    /// Flattens nested expressions by applying distributive properties.
    ///
    /// Applies transformations like:
    /// - (a + b)c = ac + bc
    /// - (a - b)c = ac - bc
    /// - -(a)b = -ab
    /// - (a + b)/c = a/c + b/c
    ///
    /// # Returns
    /// A new flattened expression
    pub fn flatten(self) -> Exp {
        match self {
            Exp::BinOp(op, lhs, rhs) => match (op, *lhs, *rhs) {
                //(a +- b)c = ac +- bc
                (BinOp::Mul, Exp::BinOp(inner_op @ (BinOp::Add | BinOp::Sub), lhs, rhs), c) => {
                    Exp::BinOp(
                        inner_op,
                        Exp::make_binop(BinOp::Mul, *lhs, c.clone()),
                        Exp::make_binop(BinOp::Mul, *rhs, c),
                    )
                    .flatten()
                }
                //c(a +- b) = ac +- bc
                (BinOp::Mul, c, Exp::BinOp(inner_op @ (BinOp::Add | BinOp::Sub), lhs, rhs)) => {
                    Exp::BinOp(
                        inner_op,
                        Exp::make_binop(BinOp::Mul, c.clone(), *lhs),
                        Exp::make_binop(BinOp::Mul, c, *rhs),
                    )
                    .flatten()
                }
                //-(a)b = -ab
                (BinOp::Mul, Exp::UnOp(UnOp::Neg, lhs), c) => Exp::UnOp(
                    UnOp::Neg,
                    Exp::make_binop(BinOp::Mul, *lhs, c).flatten().to_box(),
                ),
                //a(-b) = -ab
                (BinOp::Mul, c, Exp::UnOp(UnOp::Neg, rhs)) => Exp::UnOp(
                    UnOp::Neg,
                    Exp::make_binop(BinOp::Mul, c, *rhs).flatten().to_box(),
                ),
                //(a +- b)/c = a/c +- b/c
                (BinOp::Div, Exp::BinOp(inner_op @ (BinOp::Add | BinOp::Sub), lhs, rhs), c) => {
                    Exp::BinOp(
                        inner_op,
                        Exp::make_binop(BinOp::Div, *lhs, c.clone())
                            .flatten()
                            .to_box(),
                        Exp::make_binop(BinOp::Div, *rhs, c).flatten().to_box(),
                    )
                }

                (BinOp::Add, lhs, rhs) => {
                    Exp::BinOp(BinOp::Add, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
                (BinOp::Sub, lhs, rhs) => {
                    Exp::BinOp(BinOp::Sub, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
                (BinOp::Mul, lhs, rhs) => {
                    Exp::BinOp(BinOp::Mul, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
                (BinOp::Div, lhs, rhs) => {
                    Exp::BinOp(BinOp::Div, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
                (BinOp::And, lhs, rhs) => {
                    Exp::BinOp(BinOp::And, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
                (BinOp::Or, lhs, rhs) => {
                    Exp::BinOp(BinOp::Or, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
                (BinOp::Xor, lhs, rhs) => {
                    Exp::BinOp(BinOp::Xor, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
                (BinOp::Implies, lhs, rhs) => Exp::BinOp(
                    BinOp::Implies,
                    lhs.flatten().to_box(),
                    rhs.flatten().to_box(),
                ),
                (BinOp::Iff, lhs, rhs) => {
                    Exp::BinOp(BinOp::Iff, lhs.flatten().to_box(), rhs.flatten().to_box())
                }
            },
            _ => self,
        }
    }

    /// Checks if the expression is a leaf node (number or variable).
    ///
    /// # Returns
    /// true if the expression is a number or variable, false otherwise
    pub fn is_leaf(&self) -> bool {
        !matches!(
            self,
            Exp::BinOp(_, _, _)
                | Exp::UnOp(_, _)
                | Exp::And(_)
                | Exp::Or(_)
                | Exp::Not(_)
                | Exp::Xor(_, _)
                | Exp::Implies(_, _)
                | Exp::Iff(_, _)
        )
    }

    /// How the expression looks to an operator containing it.
    fn shape(&self) -> OperandShape {
        match self {
            Exp::BinOp(op, _, _) => OperandShape::Binary(*op),
            Exp::Xor(_, _) => OperandShape::Binary(BinOp::Xor),
            Exp::Implies(_, _) => OperandShape::Binary(BinOp::Implies),
            Exp::Iff(_, _) => OperandShape::Binary(BinOp::Iff),
            Exp::And(exps) => chain_shape(BinOp::And, exps),
            Exp::Or(exps) => chain_shape(BinOp::Or, exps),
            Exp::UnOp(_, _) | Exp::Not(_) => OperandShape::Prefix,
            //a negative number is written with a leading minus, like a negation
            Exp::Number(value) if value.is_sign_negative() => OperandShape::Prefix,
            Exp::Number(_) | Exp::Variable(_) | Exp::Abs(_) | Exp::Min(_) | Exp::Max(_) => {
                OperandShape::Atom
            }
        }
    }

    /// Formats an operand of `op`, in parentheses when the precedence requires it.
    fn operand_to_string(&self, op: BinOp, side: OperandSide) -> String {
        if op.operand_needs_parens(self.shape(), side) {
            format!("({})", self)
        } else {
            self.to_string()
        }
    }
}

/// Whether a constant number counts as true, everything except zero does.
fn num_truthy(value: f64) -> bool {
    value != 0.0
}

/// Converts a truth value into its 0/1 numeric representation.
fn logic_number(value: bool) -> f64 {
    if value { 1.0 } else { 0.0 }
}

/// Writes a constant operand of a logic operator as its truth value, so that
/// every constant counts as true unless it is zero whichever operator it is
/// under. `and` and `or` drop or absorb their constants, the binary operators
/// keep them, and the linearizer only accepts 0 and 1 there.
fn logic_operand(exp: Exp) -> Exp {
    match exp {
        Exp::Number(value) => Exp::Number(logic_number(num_truthy(value))),
        exp => exp,
    }
}

/// Simplifies an n-ary logic expression: children are simplified, nested
/// expressions of the same kind are flattened, identity constants dropped and
/// absorbing constants short-circuit the whole expression.
fn simplify_logic_nary(exps: &[Exp], is_and: bool) -> Exp {
    let mut flattened: Vec<Exp> = Vec::new();
    for exp in exps {
        let exp = exp.simplify();
        match (is_and, exp) {
            (true, Exp::And(inner)) => flattened.extend(inner),
            (false, Exp::Or(inner)) => flattened.extend(inner),
            (_, exp) => flattened.push(exp),
        }
    }
    let mut result: Vec<Exp> = Vec::new();
    for exp in flattened {
        if let Exp::Number(value) = exp {
            let truthy = num_truthy(value);
            if is_and && !truthy {
                return Exp::Number(0.0);
            }
            if !is_and && truthy {
                return Exp::Number(1.0);
            }
            //identity constants are dropped
        } else {
            result.push(exp);
        }
    }
    match result.len() {
        0 => Exp::Number(logic_number(is_and)),
        1 => result.into_iter().next().unwrap(),
        _ => {
            if is_and {
                Exp::And(result)
            } else {
                Exp::Or(result)
            }
        }
    }
}

/// The shape of an n-ary logic chain, which prints as its operand when it has
/// a single one and as a boolean literal when it has none.
fn chain_shape(op: BinOp, exps: &[Exp]) -> OperandShape {
    match exps {
        [] => OperandShape::Atom,
        [exp] => exp.shape(),
        _ => OperandShape::Binary(op),
    }
}

/// Formats `lhs op rhs`, wrapping the operands that need it.
fn binary_to_string(op: BinOp, lhs: &Exp, rhs: &Exp) -> String {
    format!(
        "{} {} {}",
        lhs.operand_to_string(op, OperandSide::Left),
        op,
        rhs.operand_to_string(op, OperandSide::Right)
    )
}

/// Formats an n-ary logic chain like `a and b and c`, an empty chain prints
/// as its identity, `true` for a conjunction and `false` for a disjunction.
fn chain_to_string(op: BinOp, exps: &[Exp], identity: &str) -> String {
    if exps.is_empty() {
        return identity.to_string();
    }
    exps.iter()
        .enumerate()
        .map(|(i, exp)| {
            let side = if i == 0 {
                OperandSide::Left
            } else {
                OperandSide::Right
            };
            exp.operand_to_string(op, side)
        })
        .collect::<Vec<_>>()
        .join(&format!(" {} ", op))
}

/// Formats a prefix operation, wrapping the operand unless it is an atom.
fn prefix_to_string(op: UnOp, exp: &Exp) -> String {
    if op.operand_needs_parens(exp.shape()) {
        format!("{}({})", op, exp)
    } else {
        format!("{}{}", op, exp)
    }
}

impl fmt::Display for Exp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Exp::Number(value) => value.to_string(),
            Exp::Variable(name) => name.clone(),
            Exp::Abs(exp) => format!("abs {{ {} }}", exp),
            Exp::And(exps) => chain_to_string(BinOp::And, exps, "true"),
            Exp::Or(exps) => chain_to_string(BinOp::Or, exps, "false"),
            Exp::Not(exp) => prefix_to_string(UnOp::Not, exp),
            Exp::Xor(lhs, rhs) => binary_to_string(BinOp::Xor, lhs, rhs),
            Exp::Implies(lhs, rhs) => binary_to_string(BinOp::Implies, lhs, rhs),
            Exp::Iff(lhs, rhs) => binary_to_string(BinOp::Iff, lhs, rhs),
            Exp::Min(exps) => format!(
                "min {{ {} }}",
                exps.iter()
                    .map(|exp| exp.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Exp::Max(exps) => format!(
                "max {{ {} }}",
                exps.iter()
                    .map(|exp| exp.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Exp::BinOp(op, lhs, rhs) => binary_to_string(*op, lhs, rhs),
            Exp::UnOp(op, exp) => prefix_to_string(*op, exp),
        };
        f.write_str(&s)
    }
}

/// Represents an optimization objective (minimize/maximize an expression).
#[derive(Debug, Serialize, Clone)]
pub struct Objective {
    /// Type of optimization (minimize or maximize)
    pub objective_type: OptimizationType,
    /// Expression to optimize
    pub rhs: Exp,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
pub const IObjective: &'static str = r#"
export type SerializedObjective = {
    objective_type: SerializedOptimizationType,
    rhs: SerializedExp
}
"#;

impl Objective {
    /// Creates a new optimization objective.
    ///
    /// # Arguments
    /// * `objective_type` - Whether to minimize or maximize
    /// * `rhs` - Expression to optimize
    pub fn new(objective_type: OptimizationType, rhs: Exp) -> Self {
        Self {
            objective_type,
            rhs,
        }
    }
}

impl fmt::Display for Objective {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.objective_type {
            //a satisfaction problem has no objective expression
            OptimizationType::Satisfy => write!(f, "{}", self.objective_type),
            OptimizationType::Min | OptimizationType::Max => {
                write!(f, "{} {}", self.objective_type, self.rhs)
            }
        }
    }
}

/// Represents a constraint in the optimization model (lhs comparison rhs).
#[derive(Debug, Clone, Serialize)]
pub struct Constraint {
    /// Name of the constraint
    name: String,
    /// Left-hand side expression
    lhs: Exp,
    /// Type of comparison (=, ≤, ≥, <, >)
    constraint_type: Comparison,
    /// Right-hand side expression
    rhs: Exp,
    /// Whether the source asserted the left-hand side without an explicit
    /// comparison.
    is_logic_assertion: bool,
    /// The source statement this constraint was compiled from. A statement
    /// with a trailing `for` gives every constraint it expands to the same
    /// span. Constraints made by the builder or by the compiler have none.
    span: Option<InputSpan>,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
pub const ICondition: &'static str = r#"
export type SerializedCondition = {
    lhs: SerializedExp,
    constraint_type: SerializedComparison,
    rhs: SerializedExp,
    is_logic_assertion: boolean,
    name: string,
    span?: InputSpan
}
"#;

impl Constraint {
    /// Creates a new constraint.
    ///
    /// # Arguments
    /// * `lhs` - Left-hand side expression
    /// * `constraint_type` - Type of comparison (=, ≤, ≥, <, >)
    /// * `rhs` - Right-hand side expression
    /// * `name` - Name of the constraint
    pub fn new(lhs: Exp, constraint_type: Comparison, rhs: Exp, name: String) -> Self {
        Self {
            name,
            lhs,
            constraint_type,
            rhs,
            is_logic_assertion: false,
            span: None,
        }
    }

    /// Creates a constraint that directly asserts a logic expression.
    pub fn new_logic_assertion(lhs: Exp, name: String) -> Self {
        Self {
            name,
            lhs,
            constraint_type: Comparison::Equal,
            rhs: Exp::Number(1.0),
            is_logic_assertion: true,
            span: None,
        }
    }

    /// Sets the source statement the constraint was compiled from.
    pub fn with_span(mut self, span: InputSpan) -> Self {
        self.span = Some(span);
        self
    }

    /// Returns the source statement the constraint was compiled from, `None`
    /// for a constraint made by the builder or by the compiler.
    pub fn span(&self) -> Option<&InputSpan> {
        self.span.as_ref()
    }

    /// Decomposes the constraint into its components.
    ///
    /// # Returns
    /// A tuple of (lhs, comparison, rhs)
    pub fn into_parts(self) -> (Exp, Comparison, Exp, String) {
        (self.lhs, self.constraint_type, self.rhs, self.name)
    }

    /// Returns the constraint name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the left-hand side expression.
    pub fn lhs(&self) -> &Exp {
        &self.lhs
    }

    /// Returns the comparison operator.
    pub fn constraint_type(&self) -> Comparison {
        self.constraint_type
    }

    /// Returns the right-hand side expression.
    pub fn rhs(&self) -> &Exp {
        &self.rhs
    }

    /// Returns whether the source used the bare logic-assertion form.
    pub fn is_logic_assertion(&self) -> bool {
        self.is_logic_assertion
    }
}

impl fmt::Display for Constraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = if self.name.is_empty() {
            "".to_string()
        } else {
            format!("{}: ", self.name)
        };
        if self.is_logic_assertion {
            write!(f, "{}{}", name, self.lhs)
        } else {
            write!(
                f,
                "{}{} {} {}",
                name, self.lhs, self.constraint_type, self.rhs
            )
        }
    }
}

/// A special ordered set of the compiled model.
///
/// In a type 1 set at most one member is nonzero, in a type 2 set at most two
/// members are nonzero and they are adjacent in the order of their weights.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SosConstraint {
    /// Name of the set, empty when the source gave none
    name: String,
    /// Whether this is a type 1 or a type 2 set
    kind: SosKind,
    /// The members as (variable name, weight), in source order
    members: Vec<(String, f64)>,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
pub const ISosConstraint: &'static str = r#"
export type SerializedSosConstraint = {
    name: string,
    kind: SerializedSosKind,
    members: [string, number][]
}
"#;

impl SosConstraint {
    /// Creates a new special ordered set.
    ///
    /// # Arguments
    /// * `name` - Name of the set, empty for an unnamed one
    /// * `kind` - Whether this is a type 1 or a type 2 set
    /// * `members` - The members as (variable name, weight)
    pub fn new(name: String, kind: SosKind, members: Vec<(String, f64)>) -> Self {
        Self {
            name,
            kind,
            members,
        }
    }

    /// Returns the set name, empty when the source gave none.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns whether this is a type 1 or a type 2 set.
    pub fn kind(&self) -> SosKind {
        self.kind
    }

    /// Returns the members as (variable name, weight), in source order.
    pub fn members(&self) -> &[(String, f64)] {
        &self.members
    }

    /// Decomposes the set into (name, kind, members).
    pub fn into_parts(self) -> (String, SosKind, Vec<(String, f64)>) {
        (self.name, self.kind, self.members)
    }

    /// Whether the weights are 1, 2, ..., n in member order, which is what a
    /// set written without weights gets.
    fn has_positional_weights(&self) -> bool {
        self.members
            .iter()
            .enumerate()
            .all(|(i, (_, weight))| *weight == (i + 1) as f64)
    }
}

impl fmt::Display for SosConstraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.name.is_empty() {
            write!(f, "{}: ", self.name)?;
        }
        let positional = self.has_positional_weights();
        let members = self
            .members
            .iter()
            .map(|(name, weight)| {
                if positional {
                    name.clone()
                } else {
                    format!("{} * {}", Exp::Number(*weight), name)
                }
            })
            .collect::<Vec<_>>();
        write_sos_body(f, self.kind, &members)
    }
}

/// Represents a complete optimization model.
///
/// Contains:
/// - An objective function to optimize
/// - A set of constraints that must be satisfied
/// - Domain information for variables
#[derive(Debug, Serialize, Clone)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct Model {
    objective: Objective,
    constraints: Vec<Constraint>,
    sos_constraints: Vec<SosConstraint>,
    domain: IndexMap<String, DomainVariable>,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
pub const IModel: &'static str = r#"
export type SerializedModel = {
    objective: SerializedObjective,
    constraints: SerializedCondition[]
    sos_constraints: SerializedSosConstraint[]
    domain: Record<string, DomainVariable>
}
"#;

impl Model {
    /// Creates a new optimization model without special ordered sets, see
    /// [`Model::with_sos_constraints`] to add them.
    ///
    /// # Arguments
    /// * `objective` - The objective function to optimize
    /// * `constraints` - Vector of constraints that must be satisfied
    /// * `domain` - Map of variable names to their domains
    pub fn new(
        objective: Objective,
        constraints: Vec<Constraint>,
        domain: IndexMap<String, DomainVariable>,
    ) -> Self {
        Self {
            objective,
            constraints,
            sos_constraints: Vec::new(),
            domain,
        }
    }

    /// Replaces the special ordered sets of the model.
    pub fn with_sos_constraints(mut self, sos_constraints: Vec<SosConstraint>) -> Self {
        self.sos_constraints = sos_constraints;
        self
    }

    /// Gets a reference to the special ordered sets.
    pub fn sos_constraints(&self) -> &Vec<SosConstraint> {
        &self.sos_constraints
    }

    /// Moves the special ordered sets out of the model, leaving none.
    pub fn take_sos_constraints(&mut self) -> Vec<SosConstraint> {
        core::mem::take(&mut self.sos_constraints)
    }

    /// Decomposes the model into its components.
    ///
    /// The special ordered sets are not part of the tuple, move them out
    /// first with [`Model::take_sos_constraints`].
    ///
    /// # Returns
    /// A tuple of (objective, constraints, domain)
    pub fn into_components(self) -> (Objective, Vec<Constraint>, IndexMap<String, DomainVariable>) {
        (self.objective, self.constraints, self.domain)
    }

    /// Gets a reference to the objective function.
    pub fn objective(&self) -> &Objective {
        &self.objective
    }

    /// Gets a reference to the constraints.
    pub fn constraints(&self) -> &Vec<Constraint> {
        &self.constraints
    }

    /// Gets a reference to the variable domains.
    pub fn domain(&self) -> &IndexMap<String, DomainVariable> {
        &self.domain
    }

    /// Gets a mutable reference to the variable domains.
    pub fn domain_mut(&mut self) -> &mut IndexMap<String, DomainVariable> {
        &mut self.domain
    }
}

impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        //the sets follow the constraints, both in the s.t. section
        let constraints = self
            .constraints
            .iter()
            .map(|constraint| constraint.to_string())
            .chain(self.sos_constraints.iter().map(|set| set.to_string()))
            .collect::<Vec<_>>()
            .join("\n    ");
        let domain: String = if !self.domain.is_empty() {
            format!(
                "\ndefine\n    {}",
                format_domain(&self.domain)
                    .split("\n")
                    .collect::<Vec<_>>()
                    .join("\n    ")
            )
        } else {
            "".to_string()
        };
        write!(f, "{}\ns.t.\n    {}{}", self.objective, constraints, domain)
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
#[cfg(target_arch = "wasm32")]
impl Model {
    pub fn to_string_wasm(&self) -> String {
        self.to_string()
    }
    pub fn serialize_wasm(&self) -> JsValue {
        serde_wasm_bindgen::to_value(&self).unwrap()
    }
}

/// Represents a set of primitive values.
pub type PrimitiveSet = Vec<Primitive>;

/// Represents different kinds of variables in the model.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "value")]
pub enum VariableKind {
    /// A single variable with a name
    Single(Spanned<String>),
    /// A tuple of variables with names
    Tuple(Vec<Spanned<String>>),
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
pub const IVariableType: &'static str = r#"
export type SerializedVariableKind = {
    type: "Single",
    value: SerializedSpanned<string>
} | {
    type: "Tuple",
    value: SerializedSpanned<string>[]
}
"#;

impl ToLatex for VariableKind {
    fn to_latex(&self) -> String {
        match self {
            VariableKind::Single(name) => name.to_string(),
            VariableKind::Tuple(names) => format!(
                "({})",
                names
                    .iter()
                    .map(|name| escape_latex(name.value()))
                    .collect::<Vec<_>>()
                    .join(",\\ ")
            ),
        }
    }
}

impl fmt::Display for VariableKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VariableKind::Single(name) => f.write_str(name),
            VariableKind::Tuple(names) => write!(
                f,
                "({})",
                names
                    .iter()
                    .map(|name| name.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

/// Evaluates the optional `name:` of a constraint or a set, flattening a
/// compound name with the current values of the iteration variables.
fn resolve_name(
    name_exp: &Option<Spanned<Variable>>,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<String, TransformError> {
    match name_exp {
        Some(v) => match v.value() {
            Variable::CompoundVariable(c) => {
                let indexes = c
                    .compute_indexes(context, fn_context)
                    .map_err(|e| e.add_span(v.span()))?;
                context
                    .flatten_compound_variable(&c.name, &indexes)
                    .map_err(|e| e.add_span(v.span()))
            }
            Variable::Variable(name) => Ok(name.clone()),
        },
        // unnamed constraints stay unnamed: generated row names would only
        // clutter the compiled output
        None => Ok(String::new()),
    }
}

/// Transforms a pre-constraint into a constraint.
///
/// # Arguments
/// * `constraint` - The pre-constraint to transform
/// * `context` - Transformer context containing variable information
/// * `fn_context` - Function context containing function definitions
///
/// # Returns
/// The transformed constraint or a transform error
pub fn transform_constraint(
    constraint: &PreConstraint,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<Constraint, TransformError> {
    let lhs = constraint.lhs.into_exp(context, fn_context)?;
    let rhs = constraint.rhs.into_exp(context, fn_context)?;
    let name = resolve_name(&constraint.name_exp, context, fn_context)?;
    let compiled = if constraint.is_logic_assertion() {
        Constraint::new_logic_assertion(lhs, name)
    } else {
        Constraint::new(lhs, constraint.constraint_type, rhs, name)
    };
    Ok(compiled.with_span(constraint.span.clone()))
}

/// Transforms a pre-constraint with iteration into multiple constraints.
///
/// # Arguments
/// * `constraint` - The pre-constraint to transform
/// * `context` - Transformer context containing variable information
/// * `fn_context` - Function context containing function definitions
///
/// # Returns
/// A vector of transformed constraints or a transform error
pub fn transform_constraint_with_iteration(
    constraint: &PreConstraint,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<Vec<Constraint>, TransformError> {
    if constraint.iteration.is_empty() {
        return Ok(vec![transform_constraint(constraint, context, fn_context)?]);
    }
    let mut results: Vec<Constraint> = Vec::new();
    recursive_set_resolver(
        &constraint.iteration,
        context,
        fn_context,
        &mut results,
        0,
        &|c| transform_constraint(constraint, c, fn_context),
    )
    .map_err(|e| e.add_span(&constraint.span))?;
    Ok(results)
}

/// A member of a special ordered set read from the source, before the weights
/// of the whole set are settled.
struct SosMember {
    name: String,
    weight: Option<f64>,
    span: InputSpan,
}

/// Whether a compiled expression is made of constants only.
fn is_constant(exp: &Exp) -> bool {
    match exp {
        Exp::Number(_) => true,
        Exp::Variable(_) => false,
        Exp::Abs(exp) | Exp::Not(exp) | Exp::UnOp(_, exp) => is_constant(exp),
        Exp::Min(exps) | Exp::Max(exps) | Exp::And(exps) | Exp::Or(exps) => {
            exps.iter().all(is_constant)
        }
        Exp::Xor(lhs, rhs)
        | Exp::Implies(lhs, rhs)
        | Exp::Iff(lhs, rhs)
        | Exp::BinOp(_, lhs, rhs) => is_constant(lhs) && is_constant(rhs),
    }
}

/// Splits `constant * variable`, in either order, into the variable name and
/// the constant expression.
fn split_weighted_member(lhs: Exp, rhs: Exp) -> Option<(String, Exp)> {
    match (lhs, rhs) {
        (Exp::Variable(name), weight) if is_constant(&weight) => Some((name, weight)),
        (weight, Exp::Variable(name)) if is_constant(&weight) => Some((name, weight)),
        (_, _) => None,
    }
}

/// Reads one member of a special ordered set.
///
/// The member is compiled with [`PreExp::into_exp`], which flattens compound
/// names and marks the variable as used, and then read structurally before
/// any simplification: simplifying would turn `0 * x` into `0` and lose a
/// member whose weight is zero.
fn read_sos_member(
    member: &PreExp,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<SosMember, TransformError> {
    let span = member.span().clone();
    let invalid = || {
        TransformError::Other(format!(
            "A member of a special ordered set must be a variable or a constant times a variable, got \"{}\"",
            member
        ))
        .add_span(&span)
    };
    let compiled = member.into_exp(context, fn_context)?;
    let (name, weight) = match compiled {
        Exp::Variable(name) => (name, None),
        Exp::BinOp(BinOp::Mul, lhs, rhs) => {
            let (name, weight) = split_weighted_member(*lhs, *rhs).ok_or_else(invalid)?;
            let weight = match weight.simplify() {
                Exp::Number(value) if value.is_finite() => value,
                other => {
                    return Err(TransformError::Other(format!(
                        "The weight of \"{}\" in a special ordered set must be a finite number, got \"{}\"",
                        name, other
                    ))
                    .add_span(&span));
                }
            };
            (name, Some(weight))
        }
        Exp::Number(_)
        | Exp::Abs(_)
        | Exp::Min(_)
        | Exp::Max(_)
        | Exp::And(_)
        | Exp::Or(_)
        | Exp::Not(_)
        | Exp::Xor(_, _)
        | Exp::Implies(_, _)
        | Exp::Iff(_, _)
        | Exp::BinOp(_, _, _)
        | Exp::UnOp(_, _) => return Err(invalid()),
    };
    Ok(SosMember { name, weight, span })
}

/// Checks the members of a set and settles their weights: a set written
/// without weights gets 1, 2, ..., n in member order, otherwise every member
/// must have one.
fn build_sos_constraint(
    name: String,
    kind: SosKind,
    members: Vec<SosMember>,
) -> Result<SosConstraint, TransformError> {
    let mut seen: IndexSet<&str> = IndexSet::new();
    for member in &members {
        if !seen.insert(&member.name) {
            return Err(TransformError::Other(format!(
                "Variable \"{}\" appears more than once in the same special ordered set",
                member.name
            ))
            .add_span(&member.span));
        }
    }
    let weighted = members.iter().find(|m| m.weight.is_some());
    let bare = members.iter().find(|m| m.weight.is_none());
    if let (Some(weighted), Some(bare)) = (weighted, bare) {
        return Err(TransformError::Other(format!(
            "The members of a special ordered set must either all have a weight or none, \"{}\" has one but \"{}\" does not",
            weighted.name, bare.name
        ))
        .add_span(&bare.span));
    }
    let members = members
        .into_iter()
        .enumerate()
        .map(|(i, member)| {
            let weight = member.weight.unwrap_or((i + 1) as f64);
            (member, weight)
        })
        .collect::<Vec<_>>();
    match kind {
        SosKind::Sos2 => {
            let mut order = members.iter().collect::<Vec<_>>();
            order.sort_by(|(_, a), (_, b)| a.total_cmp(b));
            for pair in order.windows(2) {
                let ((first, weight), (second, other)) = (pair[0], pair[1]);
                if weight == other {
                    return Err(TransformError::Other(format!(
                        "The weights of a sos2 set must be distinct, \"{}\" and \"{}\" both have weight {}",
                        first.name,
                        second.name,
                        Exp::Number(*weight)
                    ))
                    .add_span(&second.span));
                }
            }
        }
        SosKind::Sos1 => (),
    }
    let members = members
        .into_iter()
        .map(|(member, weight)| (member.name, weight))
        .collect();
    Ok(SosConstraint::new(name, kind, members))
}

/// Transforms a special ordered set without its trailing iteration into one
/// set, expanding the scope of a scoped set into its members.
///
/// # Arguments
/// * `set` - The set as written in the source
/// * `context` - Transformer context containing variable information
/// * `fn_context` - Function context containing function definitions
pub fn transform_sos_constraint(
    set: &PreSosConstraint,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<SosConstraint, TransformError> {
    compile_sos_constraint(set, context, fn_context).map_err(|e| e.add_span(&set.span))
}

fn compile_sos_constraint(
    set: &PreSosConstraint,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<SosConstraint, TransformError> {
    let name = resolve_name(&set.name_exp, context, fn_context)?;
    let members = match &set.members {
        PreSosMembers::List(members) => members
            .iter()
            .map(|member| read_sos_member(member, context, fn_context))
            .collect::<Result<Vec<_>, TransformError>>()?,
        PreSosMembers::Scoped {
            iteration,
            template,
        } => {
            let mut members = Vec::new();
            recursive_set_resolver(iteration, context, fn_context, &mut members, 0, &|c| {
                read_sos_member(template, c, fn_context)
            })?;
            members
        }
    };
    build_sos_constraint(name, set.kind, members)
}

/// Transforms a special ordered set into one set per iteration of its
/// trailing `for`, or into a single set when it has none.
///
/// # Arguments
/// * `set` - The set as written in the source
/// * `context` - Transformer context containing variable information
/// * `fn_context` - Function context containing function definitions
pub fn transform_sos_constraint_with_iteration(
    set: &PreSosConstraint,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<Vec<SosConstraint>, TransformError> {
    if set.iteration.is_empty() {
        return Ok(vec![transform_sos_constraint(set, context, fn_context)?]);
    }
    let mut results = Vec::new();
    recursive_set_resolver(&set.iteration, context, fn_context, &mut results, 0, &|c| {
        transform_sos_constraint(set, c, fn_context)
    })
    .map_err(|e| e.add_span(&set.span))?;
    Ok(results)
}

/// Transforms a pre-objective into an objective.
///
/// # Arguments
/// * `objective` - The pre-objective to transform
/// * `context` - Transformer context containing variable information
/// * `fn_context` - Function context containing function definitions
///
/// # Returns
/// The transformed objective or a transform error
pub fn transform_objective(
    objective: &PreObjective,
    context: &mut TransformerContext,
    fn_context: &FunctionContext,
) -> Result<Objective, TransformError> {
    let rhs = objective.rhs.into_exp(context, fn_context)?;
    Ok(Objective::new(objective.objective_type.clone(), rhs))
}

/// Transforms a pre-model into a complete optimization model.
///
/// # Arguments
/// * `problem` - The pre-model to transform
/// * `context` - Transformer context containing variable information
/// * `fn_context` - Function context containing function definitions
///
/// # Returns
/// The transformed model or a transform error
pub fn transform_model(
    problem: PreModel,
    mut context: TransformerContext,
    fn_context: &FunctionContext,
) -> Result<Model, TransformError> {
    let objective = transform_objective(problem.objective(), &mut context, fn_context)?;
    let mut constraints: Vec<Constraint> = Vec::new();
    let mut sos_constraints: Vec<SosConstraint> = Vec::new();
    for statement in problem.statements() {
        match statement {
            PreStatement::Constraint(constraint) => constraints.extend(
                transform_constraint_with_iteration(constraint, &mut context, fn_context)?,
            ),
            PreStatement::Sos(set) => sos_constraints.extend(
                transform_sos_constraint_with_iteration(set, &mut context, fn_context)?,
            ),
        }
    }
    let domain = context.into_components();
    Ok(Model::new(objective, constraints, domain).with_sos_constraints(sos_constraints))
}

/// Transforms a parsed problem into a complete optimization model.
///
/// # Arguments
/// * `pre_problem` - The parsed pre-model
/// * `constants` - Vector of constant values
/// * `fns` - Map of function names to implementations
///
/// # Returns
/// The transformed model or a transform error
pub fn transform_parsed_problem(
    pre_problem: PreModel,
    constants: Vec<Constant>,
    fns: &IndexMap<String, Box<dyn RoocFunction>>,
) -> Result<Model, TransformError> {
    let std = make_std();
    let fn_context = FunctionContext::new(fns, &std);
    let mut c = make_std_constants();
    c.extend(constants);
    c.extend(pre_problem.constants().clone());
    let context =
        TransformerContext::new_from_constants(c, pre_problem.domains().clone(), &fn_context)?;
    transform_model(pre_problem, context, &fn_context)
}

#[cfg(test)]
mod serialization_tests {
    use super::{Constraint, Exp, SosConstraint};
    use crate::math::{BinOp, Comparison, SosKind};
    use crate::parser::il::PreExp;
    use crate::parser::pre_model::parse_problem_source;
    use crate::utils::{InputSpan, Spanned};

    #[test]
    fn serialized_expressions_use_the_declared_tagged_shape() {
        let exp = Exp::Xor(
            Exp::Variable("a".to_string()).to_box(),
            Exp::Variable("b".to_string()).to_box(),
        );

        let serialized = serde_json::to_value(exp).unwrap();

        assert_eq!(serialized["type"], "Xor");
        assert_eq!(serialized["value"][0]["type"], "Variable");
        assert_eq!(serialized["value"][0]["value"], "a");
        assert_eq!(serialized["value"][1]["value"], "b");
    }

    #[test]
    fn serialized_pre_expressions_match_the_tuple_contract() {
        let span = InputSpan::default();
        let exp = PreExp::BinaryOperation(
            Spanned::new(BinOp::Or, span.clone()),
            PreExp::Variable(Spanned::new("a".to_string(), span.clone())).to_boxed(),
            PreExp::Variable(Spanned::new("b".to_string(), span)).to_boxed(),
        );

        let serialized = serde_json::to_value(exp).unwrap();

        assert_eq!(serialized["type"], "BinaryOperation");
        assert_eq!(serialized["value"][0]["value"]["type"], "Or");
        assert_eq!(serialized["value"][1]["type"], "Variable");
        assert_eq!(serialized["value"][1]["value"]["value"], "a");
    }

    #[test]
    fn serialized_operators_and_assertions_match_the_typescript_contract() {
        let exp = Exp::BinOp(
            BinOp::Add,
            Exp::Variable("a".to_string()).to_box(),
            Exp::Number(1.0).to_box(),
        );
        let serialized = serde_json::to_value(exp).unwrap();
        assert_eq!(serialized["value"][0]["type"], "Add");

        let assertion = Constraint::new_logic_assertion(
            Exp::Variable("flag".to_string()),
            "assert_flag".to_string(),
        );
        let serialized = serde_json::to_value(assertion).unwrap();
        assert_eq!(serialized["constraint_type"]["type"], "Equal");
        assert_eq!(serialized["is_logic_assertion"], true);

        let comparison = Constraint::new(
            Exp::Variable("flag".to_string()),
            Comparison::Equal,
            Exp::Number(1.0),
            "compare_flag".to_string(),
        );
        let serialized = serde_json::to_value(comparison).unwrap();
        assert_eq!(serialized["is_logic_assertion"], false);
        // `span?: InputSpan`: null here, undefined through serde_wasm_bindgen
        assert_eq!(serialized["span"], serde_json::Value::Null);
    }

    #[test]
    fn compiled_constraints_keep_the_span_of_their_statement() {
        use indexmap::IndexMap;
        let source =
            "min 0\ns.t.\n    x >= 1\n    c_i: x <= i for i in 2..4\ndefine\n    x as Real";
        let model = crate::RoocParser::new(source.to_string())
            .parse_and_transform(vec![], &IndexMap::new())
            .unwrap();
        let lines = model
            .constraints()
            .iter()
            .map(|constraint| constraint.span().map(|span| span.start_line))
            .collect::<Vec<_>>();
        assert_eq!(lines, [Some(3), Some(4), Some(4)]);
        // the expanded constraints share the statement span
        assert_eq!(model.constraints()[1].span(), model.constraints()[2].span());

        let serialized = serde_json::to_value(&model.constraints()[1]).unwrap();
        let mut keys = serialized
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            [
                "constraint_type",
                "is_logic_assertion",
                "lhs",
                "name",
                "rhs",
                "span"
            ]
        );
        assert_eq!(serialized["span"]["start_line"], 4);
        assert_eq!(serialized["span"]["tempered"], false);
    }

    #[test]
    fn serialized_sets_match_the_typescript_contract() {
        let set = SosConstraint::new(
            "pick".to_string(),
            SosKind::Sos2,
            vec![("x".to_string(), 0.0), ("y".to_string(), 2.5)],
        );
        assert_eq!(
            serde_json::to_value(set).unwrap(),
            serde_json::json!({
                "name": "pick",
                "kind": { "type": "Sos2" },
                "members": [["x", 0.0], ["y", 2.5]]
            })
        );

        let source =
            "min 0\ns.t.\n    sos1 { x, 2 * y }\n    s: sos2(i in 0..2) { l_i } for k in 0..1";
        let parsed = parse_problem_source(source).unwrap();
        let sets = serde_json::to_value(parsed.sos_constraints()).unwrap();
        let list = &sets[0];
        assert_eq!(list["name_exp"], serde_json::Value::Null);
        assert_eq!(list["kind"], serde_json::json!({ "type": "Sos1" }));
        assert_eq!(list["members"]["type"], "List");
        assert_eq!(list["members"]["value"][0]["type"], "Variable");
        assert_eq!(list["members"]["value"][1]["type"], "BinaryOperation");
        assert_eq!(list["iteration"], serde_json::json!([]));
        assert!(list["span"]["start"].is_number());
        let scoped = &sets[1];
        assert_eq!(scoped["name_exp"]["value"]["type"], "Variable");
        assert_eq!(scoped["name_exp"]["value"]["value"], "s");
        assert_eq!(scoped["kind"]["type"], "Sos2");
        assert_eq!(scoped["members"]["type"], "Scoped");
        assert_eq!(
            scoped["members"]["value"]["template"]["type"],
            "CompoundVariable"
        );
        assert_eq!(
            scoped["members"]["value"]["iteration"][0]["var"]["type"],
            "Single"
        );
        assert_eq!(scoped["iteration"].as_array().unwrap().len(), 1);
        let keys = |value: &serde_json::Value| {
            let mut keys = value
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            keys.sort();
            keys
        };
        assert_eq!(
            keys(scoped),
            vec!["iteration", "kind", "members", "name_exp", "span"]
        );
        let model = serde_json::to_value(&parsed).unwrap();
        assert!(model["sos_constraints"].is_array());
    }
}
