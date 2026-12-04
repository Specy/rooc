use crate::math::{BinOp, UnOp};
use crate::math::{Comparison, OptimizationType, VariableType};
use crate::parser::model_transformer::DomainVariable;
use crate::parser::model_transformer::{Constraint, Exp, Model};
use crate::solvers::SolverError;
use crate::transformers::bounds::{BoundsAnalyzer, is_affine};
use crate::transformers::linear_model::{LinearConstraint, LinearModel};
use crate::transformers::sos::sos_member_bounds;
use crate::utils::{InputSpan, fold_balanced};
use indexmap::{IndexMap, IndexSet};
use std::collections::VecDeque;
use std::fmt::Display;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueRequirement {
    PreferLower,
    PreferHigher,
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtremeKind {
    Min,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogicRequirement {
    MustBeTrue,
    MustBeFalse,
}

enum NormalizedLogicConstraint {
    Assertion {
        exp: Exp,
        requirement: LogicRequirement,
    },
    Tautology,
    Contradiction,
}

impl ValueRequirement {
    fn reversed(self) -> Self {
        match self {
            ValueRequirement::PreferLower => ValueRequirement::PreferHigher,
            ValueRequirement::PreferHigher => ValueRequirement::PreferLower,
            ValueRequirement::Exact => ValueRequirement::Exact,
        }
    }

    fn through_scale(self, coefficient: f64) -> Self {
        if coefficient < 0.0 {
            self.reversed()
        } else {
            self
        }
    }

    fn description(self) -> &'static str {
        match self {
            ValueRequirement::PreferLower => "a lower-favorable context",
            ValueRequirement::PreferHigher => "a higher-favorable context",
            ValueRequirement::Exact => "an exact-value context",
        }
    }
}

impl Exp {
    /// Converts an expression into a linear form.
    ///
    /// # Arguments
    /// * `linearizer_context` - The context containing variables and constraints
    ///
    /// # Returns
    /// * `Ok(LinearizationContext)` - The linearized expression
    /// * `Err(LinearizationError)` - If the expression cannot be linearized
    fn linearize(
        &self,
        linearizer_context: &mut Linearizer,
        requirement: ValueRequirement,
    ) -> Result<LinearizationContext, LinearizationError> {
        match self {
            Exp::BinOp(op, lhs, rhs) => match op {
                BinOp::Add => {
                    let mut lhs = lhs.linearize(linearizer_context, requirement)?;
                    let rhs = rhs.linearize(linearizer_context, requirement)?;
                    lhs.merge_add(rhs);
                    Ok(lhs)
                }
                BinOp::Sub => {
                    let mut lhs = lhs.linearize(linearizer_context, requirement)?;
                    let rhs = rhs.linearize(linearizer_context, requirement.reversed())?;
                    lhs.merge_sub(rhs);
                    Ok(lhs)
                }
                BinOp::Mul => {
                    if let Exp::Number(coefficient) = &**lhs {
                        // exact test: near-zero coefficients are still meaningful scales
                        if *coefficient == 0.0 {
                            return Ok(LinearizationContext::from_rhs(0.0));
                        }
                        let mut rhs = rhs.linearize(
                            linearizer_context,
                            requirement.through_scale(*coefficient),
                        )?;
                        rhs.mul_by(*coefficient);
                        Ok(rhs)
                    } else if let Exp::Number(coefficient) = &**rhs {
                        if *coefficient == 0.0 {
                            return Ok(LinearizationContext::from_rhs(0.0));
                        }
                        let mut lhs = lhs.linearize(
                            linearizer_context,
                            requirement.through_scale(*coefficient),
                        )?;
                        lhs.mul_by(*coefficient);
                        Ok(lhs)
                    } else {
                        Err(LinearizationError::NonLinearExpression(Box::new(
                            self.clone(),
                        )))
                    }
                }
                BinOp::Div => {
                    if let Exp::Number(divisor) = &**rhs {
                        // exact test: only a true zero divisor is an error
                        if *divisor == 0.0 {
                            return Err(LinearizationError::DivisionByZero(Box::new(self.clone())));
                        }
                        let mut lhs = lhs.linearize(
                            linearizer_context,
                            requirement.through_scale(1.0 / divisor),
                        )?;
                        lhs.div_by(*divisor);
                        Ok(lhs)
                    } else {
                        Err(LinearizationError::NonLinearExpression(Box::new(
                            self.clone(),
                        )))
                    }
                }
                BinOp::And | BinOp::Or | BinOp::Xor | BinOp::Implies | BinOp::Iff => Err(
                    LinearizationError::UnimplementedExpression(Box::new(self.clone())),
                ),
            },
            Exp::UnOp(op, exp) => match op {
                UnOp::Neg => {
                    let mut context = exp.linearize(linearizer_context, requirement.reversed())?;
                    context.mul_by(-1.0);
                    Ok(context)
                }
                UnOp::Not => Err(LinearizationError::UnimplementedExpression(Box::new(
                    self.clone(),
                ))),
            },
            Exp::Number(num) => Ok(LinearizationContext::from_rhs(*num)),
            Exp::Variable(name) => Ok(LinearizationContext::from_var(name.clone(), 1.0)),
            Exp::Min(exps) => {
                linearize_extreme(ExtremeKind::Min, exps, linearizer_context, requirement)
            }
            Exp::Max(exps) => {
                linearize_extreme(ExtremeKind::Max, exps, linearizer_context, requirement)
            }
            Exp::Not(exp) => {
                //not e is affine: 1 - e, no auxiliary variable is needed
                let mut context = exp.linearize(linearizer_context, ValueRequirement::Exact)?;
                if !is_binary_context(&context, &linearizer_context.domain) {
                    return Err(LinearizationError::NonBinaryLogicOperand(Box::new(
                        (**exp).clone(),
                    )));
                }
                context.mul_by(-1.0);
                context.add_rhs(1.0);
                Ok(context)
            }
            Exp::And(exps) => {
                if exps.is_empty() {
                    return Ok(LinearizationContext::from_rhs(1.0));
                }
                let operands =
                    linearize_binary_operands(exps, linearizer_context, ValueRequirement::Exact)?;
                let and_id = linearizer_context.and_count;
                linearizer_context.and_count += 1;
                let var_name = format!("$and_{and_id}");
                //z <= e_i for each operand, z >= sum(e_i) - (n - 1)
                let mut constraints: Vec<(Comparison, Exp)> = operands
                    .iter()
                    .map(|exp| (Comparison::LessOrEqual, exp.clone()))
                    .collect();
                constraints.push((
                    Comparison::GreaterOrEqual,
                    sub_exp(
                        sum_exps(&operands),
                        Exp::Number((operands.len() - 1) as f64),
                    ),
                ));
                reify_logic_variable(var_name, constraints, linearizer_context)
            }
            Exp::Or(exps) => {
                if exps.is_empty() {
                    return Ok(LinearizationContext::from_rhs(0.0));
                }
                let operands =
                    linearize_binary_operands(exps, linearizer_context, ValueRequirement::Exact)?;
                let or_id = linearizer_context.or_count;
                linearizer_context.or_count += 1;
                let var_name = format!("$or_{or_id}");
                //z >= e_i for each operand, z <= sum(e_i)
                let mut constraints: Vec<(Comparison, Exp)> = operands
                    .iter()
                    .map(|exp| (Comparison::GreaterOrEqual, exp.clone()))
                    .collect();
                constraints.push((Comparison::LessOrEqual, sum_exps(&operands)));
                reify_logic_variable(var_name, constraints, linearizer_context)
            }
            Exp::Implies(lhs, rhs) => {
                let operands = linearize_binary_operands(
                    &[(**lhs).clone(), (**rhs).clone()],
                    linearizer_context,
                    ValueRequirement::Exact,
                )?;
                let (a, b) = (operands[0].clone(), operands[1].clone());
                let implies_id = linearizer_context.implies_count;
                linearizer_context.implies_count += 1;
                let var_name = format!("$implies_{implies_id}");
                //z >= 1 - a, z >= b, z <= 1 - a + b
                let constraints = vec![
                    (
                        Comparison::GreaterOrEqual,
                        sub_exp(Exp::Number(1.0), a.clone()),
                    ),
                    (Comparison::GreaterOrEqual, b.clone()),
                    (
                        Comparison::LessOrEqual,
                        add_exp(sub_exp(Exp::Number(1.0), a), b),
                    ),
                ];
                reify_logic_variable(var_name, constraints, linearizer_context)
            }
            Exp::Iff(lhs, rhs) => {
                let operands = linearize_binary_operands(
                    &[(**lhs).clone(), (**rhs).clone()],
                    linearizer_context,
                    ValueRequirement::Exact,
                )?;
                let (a, b) = (operands[0].clone(), operands[1].clone());
                let iff_id = linearizer_context.iff_count;
                linearizer_context.iff_count += 1;
                let var_name = format!("$iff_{iff_id}");
                //z >= a + b - 1, z >= 1 - a - b, z <= 1 - a + b, z <= 1 + a - b
                let constraints = vec![
                    (
                        Comparison::GreaterOrEqual,
                        sub_exp(add_exp(a.clone(), b.clone()), Exp::Number(1.0)),
                    ),
                    (
                        Comparison::GreaterOrEqual,
                        sub_exp(sub_exp(Exp::Number(1.0), a.clone()), b.clone()),
                    ),
                    (
                        Comparison::LessOrEqual,
                        add_exp(sub_exp(Exp::Number(1.0), a.clone()), b.clone()),
                    ),
                    (
                        Comparison::LessOrEqual,
                        sub_exp(add_exp(Exp::Number(1.0), a), b),
                    ),
                ];
                reify_logic_variable(var_name, constraints, linearizer_context)
            }
            Exp::Xor(lhs, rhs) => {
                let operands = linearize_binary_operands(
                    &[(**lhs).clone(), (**rhs).clone()],
                    linearizer_context,
                    ValueRequirement::Exact,
                )?;
                let (a, b) = (operands[0].clone(), operands[1].clone());
                let xor_id = linearizer_context.xor_count;
                linearizer_context.xor_count += 1;
                let var_name = format!("$xor_{xor_id}");
                //z <= a + b, z >= a - b, z >= b - a, z <= 2 - a - b
                let constraints = vec![
                    (Comparison::LessOrEqual, add_exp(a.clone(), b.clone())),
                    (Comparison::GreaterOrEqual, sub_exp(a.clone(), b.clone())),
                    (Comparison::GreaterOrEqual, sub_exp(b.clone(), a.clone())),
                    (
                        Comparison::LessOrEqual,
                        sub_exp(sub_exp(Exp::Number(2.0), a), b),
                    ),
                ];
                reify_logic_variable(var_name, constraints, linearizer_context)
            }
            Exp::Abs(exp) => {
                let inner_bounds = linearizer_context.bounds.bounds_of(exp);
                let zero = Exp::Number(0.0);
                if inner_bounds.lower >= 0.0 && linearizer_context.ensure_at_least(exp, &zero) {
                    return exp.linearize(linearizer_context, requirement);
                }
                if inner_bounds.upper <= 0.0 && linearizer_context.ensure_at_most(exp, &zero) {
                    let mut value = exp.linearize(linearizer_context, requirement.reversed())?;
                    value.mul_by(-1.0);
                    return Ok(value);
                }

                let needs_exact_value = match requirement {
                    ValueRequirement::PreferLower => false,
                    ValueRequirement::PreferHigher | ValueRequirement::Exact => true,
                };
                if needs_exact_value
                    && (!inner_bounds.lower.is_finite() || !inner_bounds.upper.is_finite())
                {
                    return Err(LinearizationError::MissingFiniteBounds {
                        expression: Box::new(self.clone()),
                        requirement: requirement.description(),
                        lower: inner_bounds.lower,
                        upper: inner_bounds.upper,
                        variables: variables_without_finite_bounds(exp, &linearizer_context.bounds),
                    });
                }

                let inner = exp.linearize(linearizer_context, ValueRequirement::Exact)?;
                let inner = context_to_exp(&inner);
                let abs_id = linearizer_context.abs_count;
                linearizer_context.abs_count += 1;
                let var_name = format!("$abs_{abs_id}");
                linearizer_context.declare_variable(
                    var_name.clone(),
                    VariableType::NonNegativeReal(
                        0.0,
                        (-inner_bounds.lower).max(inner_bounds.upper),
                    ),
                )?;
                linearizer_context.add_constraint(Constraint::new(
                    Exp::Variable(var_name.clone()),
                    Comparison::GreaterOrEqual,
                    inner.clone(),
                    String::new(),
                ));
                linearizer_context.add_constraint(Constraint::new(
                    Exp::Variable(var_name.clone()),
                    Comparison::GreaterOrEqual,
                    Exp::UnOp(UnOp::Neg, inner.clone().to_box()),
                    String::new(),
                ));

                if needs_exact_value {
                    let positive_name = format!("$abs_{abs_id}_positive");
                    linearizer_context
                        .declare_variable(positive_name.clone(), VariableType::Boolean)?;
                    linearizer_context.add_constraint(Constraint::new(
                        Exp::Variable(var_name.clone()),
                        Comparison::LessOrEqual,
                        sub_exp(
                            inner.clone(),
                            mul_exp(
                                Exp::Number(2.0 * inner_bounds.lower),
                                sub_exp(Exp::Number(1.0), Exp::Variable(positive_name.clone())),
                            ),
                        ),
                        String::new(),
                    ));
                    linearizer_context.add_constraint(Constraint::new(
                        Exp::Variable(var_name.clone()),
                        Comparison::LessOrEqual,
                        add_exp(
                            Exp::UnOp(UnOp::Neg, inner.to_box()),
                            mul_exp(
                                Exp::Number(2.0 * inner_bounds.upper),
                                Exp::Variable(positive_name),
                            ),
                        ),
                        String::new(),
                    ));
                }

                Ok(LinearizationContext::from_var(var_name, 1.0))
            }
        }
    }
}

fn linearize_extreme(
    kind: ExtremeKind,
    exps: &[Exp],
    linearizer_context: &mut Linearizer,
    requirement: ValueRequirement,
) -> Result<LinearizationContext, LinearizationError> {
    let kind_name = match kind {
        ExtremeKind::Min => "min",
        ExtremeKind::Max => "max",
    };
    if exps.is_empty() {
        return Err(LinearizationError::EmptyAggregation(kind_name));
    }

    let operand_bounds = exps
        .iter()
        .map(|exp| linearizer_context.bounds.bounds_of(exp))
        .collect::<Vec<_>>();
    let mut retained_indices = Vec::with_capacity(exps.len());
    for index in 0..exps.len() {
        let mut dominated = false;
        for other_index in 0..exps.len() {
            if index == other_index {
                continue;
            }
            let bounds = operand_bounds[index];
            let other_bounds = operand_bounds[other_index];
            let other_dominates = match kind {
                ExtremeKind::Max => other_bounds.lower >= bounds.upper,
                ExtremeKind::Min => other_bounds.upper <= bounds.lower,
            };
            if !other_dominates {
                continue;
            }
            let equal_fixed = bounds.lower == bounds.upper
                && other_bounds.lower == other_bounds.upper
                && bounds.lower == other_bounds.lower;
            if equal_fixed && other_index > index {
                //of two operands fixed to the same value the first one is kept
                continue;
            }
            //the operand can only be dropped if the model enforces that the
            //other one is never worse
            let enforced = match kind {
                ExtremeKind::Max => {
                    linearizer_context.ensure_at_most(&exps[index], &exps[other_index])
                }
                ExtremeKind::Min => {
                    linearizer_context.ensure_at_least(&exps[index], &exps[other_index])
                }
            };
            if enforced {
                dominated = true;
                break;
            }
        }
        if !dominated {
            retained_indices.push(index);
        }
    }

    if retained_indices.is_empty() {
        return Err(LinearizationError::EmptyAggregation(kind_name));
    }
    if retained_indices.len() == 1 {
        return exps[retained_indices[0]].linearize(linearizer_context, requirement);
    }

    let retained_exps = retained_indices
        .iter()
        .map(|index| exps[*index].clone())
        .collect::<Vec<_>>();
    let retained_bounds = retained_indices
        .iter()
        .map(|index| operand_bounds[*index])
        .collect::<Vec<_>>();
    let extreme_exp = match kind {
        ExtremeKind::Min => Exp::Min(retained_exps.clone()),
        ExtremeKind::Max => Exp::Max(retained_exps.clone()),
    };
    let extreme_bounds = linearizer_context.bounds.bounds_of(&extreme_exp);
    let one_sided = match (kind, requirement) {
        (ExtremeKind::Max, ValueRequirement::PreferLower)
        | (ExtremeKind::Min, ValueRequirement::PreferHigher) => true,
        (ExtremeKind::Max, ValueRequirement::PreferHigher)
        | (ExtremeKind::Max, ValueRequirement::Exact)
        | (ExtremeKind::Min, ValueRequirement::PreferLower)
        | (ExtremeKind::Min, ValueRequirement::Exact) => false,
    };

    if !one_sided {
        let has_finite_bounds = match kind {
            ExtremeKind::Max => {
                extreme_bounds.upper.is_finite()
                    && retained_bounds
                        .iter()
                        .all(|bounds| bounds.lower.is_finite())
            }
            ExtremeKind::Min => {
                extreme_bounds.lower.is_finite()
                    && retained_bounds
                        .iter()
                        .all(|bounds| bounds.upper.is_finite())
            }
        };
        if !has_finite_bounds {
            return Err(LinearizationError::MissingFiniteBounds {
                expression: Box::new(extreme_exp.clone()),
                requirement: requirement.description(),
                lower: extreme_bounds.lower,
                upper: extreme_bounds.upper,
                variables: variables_without_finite_bounds(
                    &extreme_exp,
                    &linearizer_context.bounds,
                ),
            });
        }
    }

    let extreme_id = match kind {
        ExtremeKind::Min => {
            let id = linearizer_context.min_count;
            linearizer_context.min_count += 1;
            id
        }
        ExtremeKind::Max => {
            let id = linearizer_context.max_count;
            linearizer_context.max_count += 1;
            id
        }
    };
    let var_name = format!("${kind_name}_{extreme_id}");
    linearizer_context.declare_variable(
        var_name.clone(),
        VariableType::Real(extreme_bounds.lower, extreme_bounds.upper),
    )?;

    let operand_requirement = match (kind, one_sided) {
        (ExtremeKind::Max, true) => ValueRequirement::PreferLower,
        (ExtremeKind::Min, true) => ValueRequirement::PreferHigher,
        (ExtremeKind::Max, false) | (ExtremeKind::Min, false) => ValueRequirement::Exact,
    };
    let mut operands = Vec::with_capacity(retained_exps.len());
    for exp in &retained_exps {
        let value = exp.linearize(linearizer_context, operand_requirement)?;
        operands.push(context_to_exp(&value));
    }

    if one_sided {
        for operand in operands {
            let comparison = match kind {
                ExtremeKind::Min => Comparison::LessOrEqual,
                ExtremeKind::Max => Comparison::GreaterOrEqual,
            };
            linearizer_context.add_constraint(Constraint::new(
                Exp::Variable(var_name.clone()),
                comparison,
                operand,
                String::new(),
            ));
        }
        return Ok(LinearizationContext::from_var(var_name, 1.0));
    }

    let mut selectors = Vec::with_capacity(operands.len());
    for index in 0..operands.len() {
        let selector = format!("${kind_name}_{extreme_id}_select_{index}");
        linearizer_context.declare_variable(selector.clone(), VariableType::Boolean)?;
        selectors.push(Exp::Variable(selector));
    }
    for ((operand, bounds), selector) in operands
        .iter()
        .zip(retained_bounds.iter())
        .zip(selectors.iter())
    {
        match kind {
            ExtremeKind::Max => {
                linearizer_context.add_constraint(Constraint::new(
                    Exp::Variable(var_name.clone()),
                    Comparison::GreaterOrEqual,
                    operand.clone(),
                    String::new(),
                ));
                linearizer_context.add_constraint(Constraint::new(
                    Exp::Variable(var_name.clone()),
                    Comparison::LessOrEqual,
                    add_exp(
                        operand.clone(),
                        mul_exp(
                            Exp::Number(extreme_bounds.upper - bounds.lower),
                            sub_exp(Exp::Number(1.0), selector.clone()),
                        ),
                    ),
                    String::new(),
                ));
            }
            ExtremeKind::Min => {
                linearizer_context.add_constraint(Constraint::new(
                    Exp::Variable(var_name.clone()),
                    Comparison::LessOrEqual,
                    operand.clone(),
                    String::new(),
                ));
                linearizer_context.add_constraint(Constraint::new(
                    Exp::Variable(var_name.clone()),
                    Comparison::GreaterOrEqual,
                    sub_exp(
                        operand.clone(),
                        mul_exp(
                            Exp::Number(bounds.upper - extreme_bounds.lower),
                            sub_exp(Exp::Number(1.0), selector.clone()),
                        ),
                    ),
                    String::new(),
                ));
            }
        }
    }
    linearizer_context.add_constraint(Constraint::new(
        sum_exps(&selectors),
        Comparison::Equal,
        Exp::Number(1.0),
        String::new(),
    ));

    Ok(LinearizationContext::from_var(var_name, 1.0))
}

fn comparison_holds(lhs: f64, comparison: Comparison, rhs: f64) -> bool {
    match comparison {
        Comparison::LessOrEqual => lhs <= rhs,
        Comparison::GreaterOrEqual => lhs >= rhs,
        Comparison::Equal => lhs == rhs,
        Comparison::Less => lhs < rhs,
        Comparison::Greater => lhs > rhs,
    }
}

fn reversed_comparison(comparison: Comparison) -> Comparison {
    match comparison {
        Comparison::LessOrEqual => Comparison::GreaterOrEqual,
        Comparison::GreaterOrEqual => Comparison::LessOrEqual,
        Comparison::Equal => Comparison::Equal,
        Comparison::Less => Comparison::Greater,
        Comparison::Greater => Comparison::Less,
    }
}

fn is_logic_value(exp: &Exp, linearizer_context: &Linearizer) -> bool {
    match exp {
        Exp::Number(value) => *value == 0.0 || *value == 1.0,
        Exp::Variable(name) => matches!(
            linearizer_context
                .domain
                .get(name)
                .map(|variable| variable.get_type()),
            Some(VariableType::Boolean)
        ),
        Exp::And(_) | Exp::Or(_) | Exp::Xor(_, _) | Exp::Implies(_, _) | Exp::Iff(_, _) => true,
        Exp::Not(inner) => is_logic_value(inner, linearizer_context),
        Exp::BinOp(op, _, _) => match op {
            BinOp::And | BinOp::Or | BinOp::Xor | BinOp::Implies | BinOp::Iff => true,
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => false,
        },
        Exp::UnOp(op, inner) => match op {
            UnOp::Not => is_logic_value(inner, linearizer_context),
            UnOp::Neg => false,
        },
        Exp::Abs(_) | Exp::Min(_) | Exp::Max(_) => false,
    }
}

fn try_normalize_logic_constraint(
    lhs: &Exp,
    comparison: Comparison,
    rhs: &Exp,
    linearizer_context: &Linearizer,
) -> Option<NormalizedLogicConstraint> {
    let (exp, comparison, constant) = if let Exp::Number(constant) = rhs {
        if !is_logic_value(lhs, linearizer_context) {
            return None;
        }
        (lhs, comparison, *constant)
    } else if let Exp::Number(constant) = lhs {
        if !is_logic_value(rhs, linearizer_context) {
            return None;
        }
        (rhs, reversed_comparison(comparison), *constant)
    } else {
        return None;
    };
    if let Exp::Number(value) = exp {
        return Some(if comparison_holds(*value, comparison, constant) {
            NormalizedLogicConstraint::Tautology
        } else {
            NormalizedLogicConstraint::Contradiction
        });
    }
    match (
        comparison_holds(0.0, comparison, constant),
        comparison_holds(1.0, comparison, constant),
    ) {
        (false, true) => Some(NormalizedLogicConstraint::Assertion {
            exp: exp.clone(),
            requirement: LogicRequirement::MustBeTrue,
        }),
        (true, false) => Some(NormalizedLogicConstraint::Assertion {
            exp: exp.clone(),
            requirement: LogicRequirement::MustBeFalse,
        }),
        (true, true) => Some(NormalizedLogicConstraint::Tautology),
        (false, false) => Some(NormalizedLogicConstraint::Contradiction),
    }
}

fn binary_affine_value(exp: &Exp, linearizer_context: &Linearizer) -> Option<LinearizationContext> {
    match exp {
        Exp::Number(value) if *value == 0.0 || *value == 1.0 => {
            Some(LinearizationContext::from_rhs(*value))
        }
        Exp::Variable(name)
            if matches!(
                linearizer_context
                    .domain
                    .get(name)
                    .map(|variable| variable.get_type()),
                Some(VariableType::Boolean)
            ) =>
        {
            Some(LinearizationContext::from_var(name.clone(), 1.0))
        }
        Exp::Not(inner) => {
            let mut inner = binary_affine_value(inner, linearizer_context)?;
            inner.mul_by(-1.0);
            inner.add_rhs(1.0);
            Some(inner)
        }
        Exp::UnOp(op, inner) => match op {
            UnOp::Not => {
                let mut inner = binary_affine_value(inner, linearizer_context)?;
                inner.mul_by(-1.0);
                inner.add_rhs(1.0);
                Some(inner)
            }
            UnOp::Neg => None,
        },
        Exp::BinOp(op, _, _) => match op {
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::And
            | BinOp::Or
            | BinOp::Xor
            | BinOp::Implies
            | BinOp::Iff => None,
        },
        Exp::Number(_)
        | Exp::Variable(_)
        | Exp::Abs(_)
        | Exp::Min(_)
        | Exp::Max(_)
        | Exp::And(_)
        | Exp::Or(_)
        | Exp::Xor(_, _)
        | Exp::Implies(_, _)
        | Exp::Iff(_, _) => None,
    }
}

fn try_lower_affine_logic_assertion(
    exp: &Exp,
    must_be_true: bool,
    source_name: &str,
    linearizer_context: &mut Linearizer,
) -> Result<bool, LinearizationError> {
    match exp {
        Exp::Not(inner) => {
            try_lower_affine_logic_assertion(inner, !must_be_true, source_name, linearizer_context)
        }
        Exp::And(exps) => {
            let Some(operands) = exps
                .iter()
                .map(|exp| {
                    binary_affine_value(exp, linearizer_context).map(|value| context_to_exp(&value))
                })
                .collect::<Option<Vec<_>>>()
            else {
                return Ok(false);
            };
            let (comparison, rhs) = if must_be_true {
                (Comparison::Equal, operands.len() as f64)
            } else {
                (Comparison::LessOrEqual, operands.len() as f64 - 1.0)
            };
            linearizer_context.emit_constraint(
                sum_exps(&operands),
                comparison,
                Exp::Number(rhs),
                source_name.to_string(),
            )?;
            Ok(true)
        }
        Exp::Or(exps) => {
            let Some(operands) = exps
                .iter()
                .map(|exp| {
                    binary_affine_value(exp, linearizer_context).map(|value| context_to_exp(&value))
                })
                .collect::<Option<Vec<_>>>()
            else {
                return Ok(false);
            };
            linearizer_context.emit_constraint(
                sum_exps(&operands),
                if must_be_true {
                    Comparison::GreaterOrEqual
                } else {
                    Comparison::Equal
                },
                Exp::Number(if must_be_true { 1.0 } else { 0.0 }),
                source_name.to_string(),
            )?;
            Ok(true)
        }
        Exp::Implies(lhs, rhs) => {
            let Some(lhs) = binary_affine_value(lhs, linearizer_context) else {
                return Ok(false);
            };
            let Some(rhs) = binary_affine_value(rhs, linearizer_context) else {
                return Ok(false);
            };
            let lhs = context_to_exp(&lhs);
            let rhs = context_to_exp(&rhs);
            let (constraint_lhs, comparison, constraint_rhs) = if must_be_true {
                (lhs, Comparison::LessOrEqual, rhs)
            } else {
                (sub_exp(lhs, rhs), Comparison::Equal, Exp::Number(1.0))
            };
            linearizer_context.emit_constraint(
                constraint_lhs,
                comparison,
                constraint_rhs,
                source_name.to_string(),
            )?;
            Ok(true)
        }
        Exp::Iff(lhs, rhs) => {
            let Some(lhs) = binary_affine_value(lhs, linearizer_context) else {
                return Ok(false);
            };
            let Some(rhs) = binary_affine_value(rhs, linearizer_context) else {
                return Ok(false);
            };
            let lhs = context_to_exp(&lhs);
            let rhs = context_to_exp(&rhs);
            linearizer_context.emit_constraint(
                if must_be_true {
                    lhs
                } else {
                    add_exp(lhs, rhs.clone())
                },
                Comparison::Equal,
                if must_be_true { rhs } else { Exp::Number(1.0) },
                source_name.to_string(),
            )?;
            Ok(true)
        }
        Exp::Xor(lhs, rhs) => {
            let Some(lhs) = binary_affine_value(lhs, linearizer_context) else {
                return Ok(false);
            };
            let Some(rhs) = binary_affine_value(rhs, linearizer_context) else {
                return Ok(false);
            };
            let lhs = context_to_exp(&lhs);
            let rhs = context_to_exp(&rhs);
            linearizer_context.emit_constraint(
                if must_be_true {
                    add_exp(lhs, rhs.clone())
                } else {
                    lhs
                },
                Comparison::Equal,
                if must_be_true { Exp::Number(1.0) } else { rhs },
                source_name.to_string(),
            )?;
            Ok(true)
        }
        Exp::Number(_) | Exp::Variable(_) => {
            let Some(value) = binary_affine_value(exp, linearizer_context) else {
                return Ok(false);
            };
            linearizer_context.emit_constraint(
                context_to_exp(&value),
                Comparison::Equal,
                Exp::Number(if must_be_true { 1.0 } else { 0.0 }),
                source_name.to_string(),
            )?;
            Ok(true)
        }
        Exp::UnOp(op, inner) => match op {
            UnOp::Not => try_lower_affine_logic_assertion(
                inner,
                !must_be_true,
                source_name,
                linearizer_context,
            ),
            UnOp::Neg => Ok(false),
        },
        Exp::BinOp(op, _, _) => match op {
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::And
            | BinOp::Or
            | BinOp::Xor
            | BinOp::Implies
            | BinOp::Iff => Ok(false),
        },
        Exp::Abs(_) | Exp::Min(_) | Exp::Max(_) => Ok(false),
    }
}

fn lower_logic_assertion(
    exp: &Exp,
    must_be_true: bool,
    source_name: &str,
    linearizer_context: &mut Linearizer,
) -> Result<(), LinearizationError> {
    if let Exp::Number(value) = exp {
        if *value != 0.0 && *value != 1.0 {
            return Err(LinearizationError::NonBinaryLogicOperand(Box::new(
                exp.clone(),
            )));
        }
        let value_is_true = *value == 1.0;
        if value_is_true != must_be_true {
            linearizer_context.emit_constraint(
                Exp::Number(0.0),
                Comparison::Equal,
                Exp::Number(1.0),
                source_name.to_string(),
            )?;
        }
        return Ok(());
    }
    if try_lower_affine_logic_assertion(exp, must_be_true, source_name, linearizer_context)? {
        return Ok(());
    }

    match exp {
        Exp::And(exps) => {
            if must_be_true {
                for exp in exps {
                    lower_logic_assertion(exp, true, source_name, linearizer_context)?;
                }
            } else {
                let mut witnesses = Vec::with_capacity(exps.len());
                for exp in exps {
                    witnesses.push(directional_logic_witness(exp, false, linearizer_context)?);
                }
                linearizer_context.emit_constraint(
                    sum_exps(&witnesses),
                    Comparison::GreaterOrEqual,
                    Exp::Number(1.0),
                    source_name.to_string(),
                )?;
            }
            Ok(())
        }
        Exp::Or(exps) => {
            if must_be_true {
                let mut witnesses = Vec::with_capacity(exps.len());
                for exp in exps {
                    witnesses.push(directional_logic_witness(exp, true, linearizer_context)?);
                }
                linearizer_context.emit_constraint(
                    sum_exps(&witnesses),
                    Comparison::GreaterOrEqual,
                    Exp::Number(1.0),
                    source_name.to_string(),
                )?;
            } else {
                for exp in exps {
                    lower_logic_assertion(exp, false, source_name, linearizer_context)?;
                }
            }
            Ok(())
        }
        Exp::Not(inner) => {
            lower_logic_assertion(inner, !must_be_true, source_name, linearizer_context)
        }
        Exp::Implies(lhs, rhs) => {
            if must_be_true {
                let witnesses = vec![
                    directional_logic_witness(lhs, false, linearizer_context)?,
                    directional_logic_witness(rhs, true, linearizer_context)?,
                ];
                linearizer_context.emit_constraint(
                    sum_exps(&witnesses),
                    Comparison::GreaterOrEqual,
                    Exp::Number(1.0),
                    source_name.to_string(),
                )
            } else {
                lower_logic_assertion(lhs, true, source_name, linearizer_context)?;
                lower_logic_assertion(rhs, false, source_name, linearizer_context)
            }
        }
        Exp::Iff(lhs, rhs) => {
            let operands = linearize_binary_operands(
                &[(**lhs).clone(), (**rhs).clone()],
                linearizer_context,
                ValueRequirement::Exact,
            )?;
            if must_be_true {
                linearizer_context.emit_constraint(
                    operands[0].clone(),
                    Comparison::Equal,
                    operands[1].clone(),
                    source_name.to_string(),
                )
            } else {
                linearizer_context.emit_constraint(
                    add_exp(operands[0].clone(), operands[1].clone()),
                    Comparison::Equal,
                    Exp::Number(1.0),
                    source_name.to_string(),
                )
            }
        }
        Exp::Xor(lhs, rhs) => {
            let operands = linearize_binary_operands(
                &[(**lhs).clone(), (**rhs).clone()],
                linearizer_context,
                ValueRequirement::Exact,
            )?;
            if must_be_true {
                linearizer_context.emit_constraint(
                    add_exp(operands[0].clone(), operands[1].clone()),
                    Comparison::Equal,
                    Exp::Number(1.0),
                    source_name.to_string(),
                )
            } else {
                linearizer_context.emit_constraint(
                    operands[0].clone(),
                    Comparison::Equal,
                    operands[1].clone(),
                    source_name.to_string(),
                )
            }
        }
        Exp::UnOp(op, inner) => match op {
            UnOp::Not => {
                lower_logic_assertion(inner, !must_be_true, source_name, linearizer_context)
            }
            UnOp::Neg => Err(LinearizationError::NonBinaryLogicOperand(Box::new(
                exp.clone(),
            ))),
        },
        Exp::Variable(_) => {
            let value = binary_affine_value(exp, linearizer_context)
                .ok_or_else(|| LinearizationError::NonBinaryLogicOperand(Box::new(exp.clone())))?;
            linearizer_context.emit_constraint(
                context_to_exp(&value),
                Comparison::Equal,
                Exp::Number(if must_be_true { 1.0 } else { 0.0 }),
                source_name.to_string(),
            )
        }
        Exp::BinOp(op, _, _) => match op {
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::And
            | BinOp::Or
            | BinOp::Xor
            | BinOp::Implies
            | BinOp::Iff => Err(LinearizationError::NonBinaryLogicOperand(Box::new(
                exp.clone(),
            ))),
        },
        Exp::Number(_) | Exp::Abs(_) | Exp::Min(_) | Exp::Max(_) => Err(
            LinearizationError::NonBinaryLogicOperand(Box::new(exp.clone())),
        ),
    }
}

fn directional_logic_witness(
    exp: &Exp,
    witness_truth: bool,
    linearizer_context: &mut Linearizer,
) -> Result<Exp, LinearizationError> {
    if let Some(mut value) = binary_affine_value(exp, linearizer_context) {
        if !witness_truth {
            value.mul_by(-1.0);
            value.add_rhs(1.0);
        }
        return Ok(context_to_exp(&value));
    }

    match exp {
        Exp::And(exps) => {
            let mut children = Vec::with_capacity(exps.len());
            for exp in exps {
                children.push(directional_logic_witness(
                    exp,
                    witness_truth,
                    linearizer_context,
                )?);
            }
            let witness_id = linearizer_context.logic_witness_count;
            linearizer_context.logic_witness_count += 1;
            let witness_name = format!("$logic_witness_{witness_id}");
            linearizer_context.declare_variable(witness_name.clone(), VariableType::Boolean)?;
            if witness_truth {
                for child in children {
                    linearizer_context.emit_constraint(
                        Exp::Variable(witness_name.clone()),
                        Comparison::LessOrEqual,
                        child,
                        String::new(),
                    )?;
                }
            } else {
                linearizer_context.emit_constraint(
                    Exp::Variable(witness_name.clone()),
                    Comparison::LessOrEqual,
                    sum_exps(&children),
                    String::new(),
                )?;
            }
            Ok(Exp::Variable(witness_name))
        }
        Exp::Or(exps) => {
            let mut children = Vec::with_capacity(exps.len());
            for exp in exps {
                children.push(directional_logic_witness(
                    exp,
                    witness_truth,
                    linearizer_context,
                )?);
            }
            let witness_id = linearizer_context.logic_witness_count;
            linearizer_context.logic_witness_count += 1;
            let witness_name = format!("$logic_witness_{witness_id}");
            linearizer_context.declare_variable(witness_name.clone(), VariableType::Boolean)?;
            if witness_truth {
                linearizer_context.emit_constraint(
                    Exp::Variable(witness_name.clone()),
                    Comparison::LessOrEqual,
                    sum_exps(&children),
                    String::new(),
                )?;
            } else {
                for child in children {
                    linearizer_context.emit_constraint(
                        Exp::Variable(witness_name.clone()),
                        Comparison::LessOrEqual,
                        child,
                        String::new(),
                    )?;
                }
            }
            Ok(Exp::Variable(witness_name))
        }
        Exp::Not(inner) => directional_logic_witness(inner, !witness_truth, linearizer_context),
        Exp::Implies(lhs, rhs) => directional_logic_witness(
            &Exp::Or(vec![Exp::Not((**lhs).clone().to_box()), (**rhs).clone()]),
            witness_truth,
            linearizer_context,
        ),
        Exp::Iff(lhs, rhs) => {
            let operands = linearize_binary_operands(
                &[(**lhs).clone(), (**rhs).clone()],
                linearizer_context,
                ValueRequirement::Exact,
            )?;
            let a = operands[0].clone();
            let b = operands[1].clone();
            let witness_id = linearizer_context.logic_witness_count;
            linearizer_context.logic_witness_count += 1;
            let witness_name = format!("$logic_witness_{witness_id}");
            linearizer_context.declare_variable(witness_name.clone(), VariableType::Boolean)?;
            let upper_bounds = if witness_truth {
                vec![
                    add_exp(sub_exp(Exp::Number(1.0), a.clone()), b.clone()),
                    sub_exp(add_exp(Exp::Number(1.0), a), b),
                ]
            } else {
                vec![
                    add_exp(a.clone(), b.clone()),
                    sub_exp(sub_exp(Exp::Number(2.0), a), b),
                ]
            };
            for upper_bound in upper_bounds {
                linearizer_context.emit_constraint(
                    Exp::Variable(witness_name.clone()),
                    Comparison::LessOrEqual,
                    upper_bound,
                    String::new(),
                )?;
            }
            Ok(Exp::Variable(witness_name))
        }
        Exp::Xor(lhs, rhs) => directional_logic_witness(
            &Exp::Iff((**lhs).clone().to_box(), (**rhs).clone().to_box()),
            !witness_truth,
            linearizer_context,
        ),
        Exp::UnOp(op, inner) => match op {
            UnOp::Not => directional_logic_witness(inner, !witness_truth, linearizer_context),
            UnOp::Neg => Err(LinearizationError::NonBinaryLogicOperand(Box::new(
                exp.clone(),
            ))),
        },
        Exp::BinOp(op, _, _) => match op {
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::And
            | BinOp::Or
            | BinOp::Xor
            | BinOp::Implies
            | BinOp::Iff => Err(LinearizationError::NonBinaryLogicOperand(Box::new(
                exp.clone(),
            ))),
        },
        Exp::Number(_) | Exp::Variable(_) | Exp::Abs(_) | Exp::Min(_) | Exp::Max(_) => Err(
            LinearizationError::NonBinaryLogicOperand(Box::new(exp.clone())),
        ),
    }
}

/// Rebuilds a linear expression from a linearization context, as the sum of
/// its terms plus the constant.
fn context_to_exp(context: &LinearizationContext) -> Exp {
    let constant = Exp::Number(context.rhs());
    let terms = context
        .vars()
        .iter()
        .map(|(name, coeff)| mul_exp(Exp::Number(*coeff), Exp::Variable(name.clone())));
    fold_balanced(std::iter::once(constant).chain(terms), add_exp)
        .expect("the constant is always a term")
}

/// Checks that a linearized expression is guaranteed to take 0/1 values so it
/// can be used as a logic operand: a 0/1 constant, a boolean variable or a
/// negated boolean variable (1 - x). Reified logic expressions are single
/// boolean auxiliary variables, so they pass this check too.
fn is_binary_context(
    context: &LinearizationContext,
    domain: &IndexMap<String, DomainVariable>,
) -> bool {
    match context.vars().len() {
        0 => context.rhs() == 0.0 || context.rhs() == 1.0,
        1 => {
            let (name, coeff) = context.vars().get_index(0).unwrap();
            let is_boolean = matches!(
                domain.get(name).map(|d| d.get_type()),
                Some(VariableType::Boolean)
            );
            is_boolean
                && ((*coeff == 1.0 && context.rhs() == 0.0)
                    || (*coeff == -1.0 && context.rhs() == 1.0))
        }
        2.. => false,
    }
}

/// Linearizes the operands of a logic expression, validating that each one is
/// a 0/1 valued expression, and rebuilds them as linear expressions.
fn linearize_binary_operands(
    exps: &[Exp],
    linearizer_context: &mut Linearizer,
    requirement: ValueRequirement,
) -> Result<Vec<Exp>, LinearizationError> {
    exps.iter()
        .map(|exp| {
            let context = exp.linearize(linearizer_context, requirement)?;
            if !is_binary_context(&context, &linearizer_context.domain) {
                return Err(LinearizationError::NonBinaryLogicOperand(Box::new(
                    exp.clone(),
                )));
            }
            Ok(context_to_exp(&context))
        })
        .collect()
}

/// Declares a boolean auxiliary variable tied to the given constraints and
/// returns it as the linearized value of a logic expression.
fn reify_logic_variable(
    var_name: String,
    constraints: Vec<(Comparison, Exp)>,
    linearizer_context: &mut Linearizer,
) -> Result<LinearizationContext, LinearizationError> {
    for (comparison, rhs) in constraints {
        linearizer_context.add_constraint(Constraint::new(
            Exp::Variable(var_name.clone()),
            comparison,
            rhs,
            String::new(),
        ));
    }
    linearizer_context.declare_variable(var_name.clone(), VariableType::Boolean)?;
    Ok(LinearizationContext::from_var(var_name, 1.0))
}

fn add_exp(lhs: Exp, rhs: Exp) -> Exp {
    Exp::BinOp(BinOp::Add, lhs.to_box(), rhs.to_box())
}

fn sub_exp(lhs: Exp, rhs: Exp) -> Exp {
    Exp::BinOp(BinOp::Sub, lhs.to_box(), rhs.to_box())
}

fn mul_exp(lhs: Exp, rhs: Exp) -> Exp {
    Exp::BinOp(BinOp::Mul, lhs.to_box(), rhs.to_box())
}

/// Adds up the expressions as a balanced tree, so that long sums stay shallow.
fn sum_exps(exps: &[Exp]) -> Exp {
    fold_balanced(exps.iter().cloned(), add_exp).unwrap_or(Exp::Number(0.0))
}

fn variables_without_finite_bounds(exp: &Exp, bounds: &BoundsAnalyzer) -> Vec<String> {
    let mut variables = IndexSet::new();
    let mut pending = vec![exp];
    while let Some(current) = pending.pop() {
        match current {
            Exp::Number(_) => {}
            Exp::Variable(name) => {
                variables.insert(name.clone());
            }
            Exp::Abs(inner) | Exp::Not(inner) | Exp::UnOp(_, inner) => {
                pending.push(inner);
            }
            Exp::Min(exps) | Exp::Max(exps) | Exp::And(exps) | Exp::Or(exps) => {
                pending.extend(exps);
            }
            Exp::Xor(lhs, rhs)
            | Exp::Implies(lhs, rhs)
            | Exp::Iff(lhs, rhs)
            | Exp::BinOp(_, lhs, rhs) => {
                pending.push(lhs);
                pending.push(rhs);
            }
        }
    }
    let mut variables = variables
        .into_iter()
        .filter(|name| {
            let variable = Exp::Variable(name.clone());
            let bounds = bounds.bounds_of(&variable);
            !bounds.lower.is_finite() || !bounds.upper.is_finite()
        })
        .collect::<Vec<_>>();
    variables.sort();
    variables
}

/// Represents an intermediate linear constraint during the linearization process.
#[derive(Debug)]
struct MidLinearConstraint {
    name: String,
    lhs: IndexMap<String, f64>,
    rhs: f64,
    comparison: Comparison,
    span: Option<InputSpan>,
}

impl MidLinearConstraint {
    /// Creates a new constraint from a linearization context.
    ///
    /// # Arguments
    /// * `context` - The linearization context
    /// * `comparison` - The comparison operator
    /// * `span` - The source statement the row comes from, if any
    pub fn new_from_linearized_context(
        context: LinearizationContext,
        comparison: Comparison,
        name: String,
        span: Option<InputSpan>,
    ) -> Self {
        MidLinearConstraint {
            lhs: context.current_vars,
            rhs: -context.current_rhs,
            comparison,
            name,
            span,
        }
    }

    /// Converts to a final LinearConstraint, which keeps only the nonzero
    /// coefficients.
    ///
    /// # Arguments
    /// * `vars` - Mapping of variable names to their positions
    pub fn into_linear_constraint(self, vars: &IndexMap<String, usize>) -> LinearConstraint {
        // Skip names not present in `vars` rather than panicking, like extract_coeffs.
        let terms = self
            .lhs
            .iter()
            .filter_map(|(name, value)| vars.get(name).map(|index| (*index, *value)));
        let constraint =
            LinearConstraint::new_sparse(terms, self.comparison, self.rhs).with_name(&self.name);
        match self.span {
            Some(span) => constraint.with_source_span(span),
            None => constraint,
        }
    }
}

/// Manages the linearization process for expressions and constraints.
#[derive(Default)]
pub struct Linearizer {
    constraints: VecDeque<Constraint>,
    linear_constraints: Vec<MidLinearConstraint>,
    min_count: u32,
    max_count: u32,
    abs_count: u32,
    and_count: u32,
    or_count: u32,
    xor_count: u32,
    implies_count: u32,
    iff_count: u32,
    logic_witness_count: u32,
    domain: IndexMap<String, DomainVariable>,
    /// Bounds implied by the whole model. They size the big-M rows and the
    /// auxiliary variables, where a bound can only cut off points that the
    /// model already excludes.
    bounds: BoundsAnalyzer,
    /// Bounds that the linear model enforces whatever happens to the
    /// nonlinear constraints: declared domains and affine rows. Rewrites that
    /// drop part of an expression have to be justified by these, see
    /// [`Linearizer::state_fact`].
    enforced_bounds: BoundsAnalyzer,
    /// Facts already stated as extra rows, so each one is emitted once.
    stated_facts: IndexSet<String>,
    /// The source statement of the constraint being linearized, `None` while
    /// the objective is. Every row emitted and every constraint queued in the
    /// meantime belongs to it.
    current_span: Option<InputSpan>,
}

/// Brings an expression to the shape the linearizer works on. Constants are
/// folded before distributing: otherwise `(5 - 2) * abs { x }` becomes
/// `5 * abs { x } - 2 * abs { x }`, which linearizes the absolute value twice
/// and asks for the exact value of the subtracted copy.
fn normalize(exp: Exp) -> Exp {
    exp.simplify().flatten().simplify()
}

impl Linearizer {
    /// Creates a new empty Linearizer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a Linearizer with initial constraints and domain.
    ///
    /// # Arguments
    /// * `constraints` - Initial constraints to process
    /// * `domain` - Variable domain information
    pub fn new_from(
        constraints: Vec<Constraint>,
        domain: IndexMap<String, DomainVariable>,
    ) -> Self {
        let bounds = BoundsAnalyzer::analyze(&domain, &constraints);
        let enforced_bounds = BoundsAnalyzer::analyze_affine(&domain, &constraints);
        Self {
            constraints: constraints.into_iter().collect(),
            domain,
            bounds,
            enforced_bounds,
            ..Self::default()
        }
    }

    /// Adds a constraint to be processed.
    ///
    /// A constraint without a span takes the span of the constraint being
    /// linearized, as it is one of its auxiliary constraints.
    ///
    /// # Arguments
    /// * `constraint` - The constraint to add
    pub fn add_constraint(&mut self, constraint: Constraint) {
        let constraint = match (constraint.span(), &self.current_span) {
            (None, Some(span)) => constraint.with_span(span.clone()),
            (Some(_), _) | (None, None) => constraint,
        };
        self.constraints.push_front(constraint);
    }

    /// Returns a reference to the current constraints.
    pub fn constraints(&self) -> &VecDeque<Constraint> {
        &self.constraints
    }

    /// Removes and returns the next constraint to process.
    pub fn pop_constraint(&mut self) -> Option<Constraint> {
        self.constraints.pop_front()
    }

    fn emit_constraint(
        &mut self,
        lhs: Exp,
        comparison: Comparison,
        rhs: Exp,
        name: String,
    ) -> Result<(), LinearizationError> {
        let exp = normalize(Exp::BinOp(BinOp::Sub, lhs.to_box(), rhs.to_box()));
        let requirement = match comparison {
            Comparison::LessOrEqual | Comparison::Less => ValueRequirement::PreferLower,
            Comparison::GreaterOrEqual | Comparison::Greater => ValueRequirement::PreferHigher,
            Comparison::Equal => ValueRequirement::Exact,
        };
        let value = exp.linearize(self, requirement)?;
        self.linear_constraints
            .push(MidLinearConstraint::new_from_linearized_context(
                value,
                comparison,
                name,
                self.current_span.clone(),
            ));
        Ok(())
    }

    /// Makes sure the linear model enforces `lhs >= rhs`, see
    /// [`Linearizer::state_fact`]. Returns false if it can not.
    fn ensure_at_least(&mut self, lhs: &Exp, rhs: &Exp) -> bool {
        let enforced =
            self.enforced_bounds.bounds_of(lhs).lower >= self.enforced_bounds.bounds_of(rhs).upper;
        enforced || self.state_fact(lhs, Comparison::GreaterOrEqual, rhs)
    }

    /// Makes sure the linear model enforces `lhs <= rhs`, see
    /// [`Linearizer::state_fact`]. Returns false if it can not.
    fn ensure_at_most(&mut self, lhs: &Exp, rhs: &Exp) -> bool {
        let enforced =
            self.enforced_bounds.bounds_of(lhs).upper <= self.enforced_bounds.bounds_of(rhs).lower;
        enforced || self.state_fact(lhs, Comparison::LessOrEqual, rhs)
    }

    /// States as an extra row a fact that the bounds analysis proved, so that
    /// a rewrite relying on it keeps the model equivalent.
    ///
    /// The analysis also reads bounds out of the nonlinear constraints, which
    /// are the ones being rewritten, and a constraint simplified through a
    /// bound that only it implies no longer implies it: `abs { x } <= x`
    /// proves `x >= 0`, which would turn it into `x <= x`. A rewrite that
    /// drops part of an expression therefore needs its fact to hold on its
    /// own, through the declared domains and the affine rows or through the
    /// row added here.
    ///
    /// Only affine facts are stated, a nonlinear one would need a rewrite of
    /// its own. Returns false when the fact is not affine, in which case the
    /// caller keeps the general formulation.
    fn state_fact(&mut self, lhs: &Exp, comparison: Comparison, rhs: &Exp) -> bool {
        if !is_affine(lhs) || !is_affine(rhs) {
            return false;
        }
        //a constant goes on the right, so the row reads like a variable bound
        let (lhs, comparison, rhs) = match (lhs, rhs) {
            (Exp::Number(_), Exp::Number(_)) => (lhs, comparison, rhs),
            (Exp::Number(_), _) => (rhs, reversed_comparison(comparison), lhs),
            (_, _) => (lhs, comparison, rhs),
        };
        let fact = Constraint::new(lhs.clone(), comparison, rhs.clone(), String::new());
        if self.stated_facts.insert(fact.to_string()) {
            self.add_constraint(fact);
        }
        true
    }

    /// Declares a new variable in the domain.
    ///
    /// # Arguments
    /// * `name` - Variable name
    /// * `as_type` - Variable type
    pub fn declare_variable(
        &mut self,
        name: String,
        as_type: VariableType,
    ) -> Result<(), LinearizationError> {
        if self.domain.contains_key(&name) {
            return Err(LinearizationError::VarAlreadyDeclared(name));
        }
        self.bounds.insert_variable(name.clone(), &as_type);
        self.enforced_bounds.insert_variable(name.clone(), &as_type);
        let mut var = DomainVariable::new(as_type, InputSpan::default());
        var.increment_usage();
        self.domain.insert(name, var);
        Ok(())
    }

    /// Returns names of all variables that are used in constraints.
    pub fn used_variables(&self) -> Vec<String> {
        self.domain
            .iter()
            .filter(|(_, v)| v.is_used())
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Converts a model into linear form.
    ///
    /// # Arguments
    /// * `model` - The model to linearize
    ///
    /// # Returns
    /// * `Ok(LinearModel)` - The linearized model
    /// * `Err(LinearizationError)` - If linearization fails
    pub fn linearize(mut model: Model) -> Result<LinearModel, LinearizationError> {
        // the sets are not part of the components, they pass through as they are
        let sos_constraints = model.take_sos_constraints();
        let (objective, constraints, domain) = model.into_components();
        let mut context = Linearizer::new_from(constraints, domain);
        let objective_type = objective.objective_type.clone();
        let objective_exp = normalize(objective.rhs);
        let objective_requirement = match &objective_type {
            OptimizationType::Min => ValueRequirement::PreferLower,
            OptimizationType::Max => ValueRequirement::PreferHigher,
            OptimizationType::Satisfy => ValueRequirement::Exact,
        };
        let linearized_objective = objective_exp.linearize(&mut context, objective_requirement)?;
        while let Some(constraint) = context.pop_constraint() {
            context.current_span = constraint.span().cloned();
            let is_logic_assertion = constraint.is_logic_assertion();
            let (lhs, op, rhs, name) = constraint.into_parts();
            let lhs = normalize(lhs);
            let rhs = normalize(rhs);
            if is_logic_assertion {
                lower_logic_assertion(&lhs, true, &name, &mut context)?;
                continue;
            }
            if let Some(normalized) = try_normalize_logic_constraint(&lhs, op, &rhs, &context) {
                match normalized {
                    NormalizedLogicConstraint::Tautology => continue,
                    NormalizedLogicConstraint::Contradiction => {
                        context.emit_constraint(
                            Exp::Number(0.0),
                            Comparison::Equal,
                            Exp::Number(1.0),
                            name,
                        )?;
                        continue;
                    }
                    NormalizedLogicConstraint::Assertion { exp, requirement } => {
                        let must_be_true = match requirement {
                            LogicRequirement::MustBeTrue => true,
                            LogicRequirement::MustBeFalse => false,
                        };
                        lower_logic_assertion(&exp, must_be_true, &name, &mut context)?;
                        continue;
                    }
                }
            }
            context.emit_constraint(lhs, op, rhs, name)?;
        }

        let mut linear_constraints = std::mem::take(&mut context.linear_constraints);
        // only user-provided names need dedup; generated rows stay unnamed.
        // duplicates get a __{n} suffix, which is still valid rooc syntax, and
        // a suffixed candidate never shadows a name the user wrote themselves
        let source_names: IndexSet<String> = linear_constraints
            .iter()
            .filter(|constraint| !constraint.name.is_empty())
            .map(|constraint| constraint.name.clone())
            .collect();
        let mut assigned_names: IndexSet<String> = IndexSet::new();
        for constraint in &mut linear_constraints {
            if constraint.name.is_empty() || assigned_names.insert(constraint.name.clone()) {
                continue;
            }
            let mut counter = 2usize;
            loop {
                let candidate = format!("{}__{}", constraint.name, counter);
                if !source_names.contains(&candidate) && !assigned_names.contains(&candidate) {
                    assigned_names.insert(candidate.clone());
                    constraint.name = candidate;
                    break;
                }
                counter += 1;
            }
        }
        let mut vars = context.used_variables();
        vars.sort();
        let domain = context
            .domain
            .into_iter()
            .filter(|(_, variable)| variable.is_used())
            .collect::<IndexMap<String, DomainVariable>>();
        let vars_indexes: IndexMap<String, usize> = vars
            .iter()
            .enumerate()
            .map(|(i, name)| (name.clone(), i))
            .collect();
        let linear_constraints: Vec<LinearConstraint> = linear_constraints
            .into_iter()
            .map(|c| c.into_linear_constraint(&vars_indexes))
            .collect();
        let objective_coeffs = extract_coeffs(&linearized_objective.current_vars, &vars_indexes);
        let objective_offset = linearized_objective.current_rhs;
        let mut linear_model = LinearModel::new_from_parts(
            objective_coeffs,
            objective_type,
            objective_offset,
            linear_constraints,
            vars,
            domain,
        );
        for (position, set) in sos_constraints.into_iter().enumerate() {
            let (name, kind, members) = set.into_parts();
            let mut indexed_members = Vec::with_capacity(members.len());
            for (variable, weight) in members {
                // unlike a term of a row, a member that the model does not
                // know can not be skipped: the set would lose it silently
                let Some(index) = vars_indexes.get(&variable) else {
                    let set = if name.is_empty() {
                        format!("#{}", position + 1)
                    } else {
                        name
                    };
                    return Err(LinearizationError::InvalidSpecialOrderedSet {
                        set,
                        reason: format!("the variable \"{}\" is not declared", variable),
                    });
                };
                indexed_members.push((*index, weight));
            }
            linear_model.add_named_sos(kind, indexed_members, &name);
        }
        // every solver needs the members of a set to be bounded, and they
        // run this same check on the linear model: a model that passes here
        // can not fail it later
        check_sos(sos_member_bounds(&linear_model).map(|_| ()))?;
        Ok(linear_model)
    }
}

/// Turns the outcome of a check on the special ordered sets of the linear
/// model into a linearization outcome. An infeasible model is not an error
/// here: it is well formed, and it is the solver that reports it.
fn check_sos(outcome: Result<(), SolverError>) -> Result<(), LinearizationError> {
    let Err(error) = outcome else {
        return Ok(());
    };
    match error {
        SolverError::Infeasible => Ok(()),
        SolverError::InvalidSpecialOrderedSet { set, reason } => {
            Err(LinearizationError::InvalidSpecialOrderedSet { set, reason })
        }
        SolverError::UnboundedSosMember { set, variables } => {
            Err(LinearizationError::UnboundedSosMember { set, variables })
        }
        // the checks on the sets return none of these
        SolverError::InvalidDomain { .. }
        | SolverError::TooLarge { .. }
        | SolverError::DidNotSolve
        | SolverError::Unbounded
        | SolverError::Other(_)
        | SolverError::UnimplementedOptimizationType { .. }
        | SolverError::UnavailableComparison { .. }
        | SolverError::UnsupportedSpecialOrderedSets { .. } => {
            Err(LinearizationError::InvalidSpecialOrderedSet {
                set: String::new(),
                reason: error.to_string(),
            })
        }
    }
}

fn extract_coeffs(exp: &IndexMap<String, f64>, vars: &IndexMap<String, usize>) -> Vec<f64> {
    let mut vec = vec![0.0; vars.len()];
    for (name, val) in exp.iter() {
        // Skip names not present in `vars` rather than panicking (defensive: the normal
        // pipeline marks every referenced variable as used before this runs).
        if let Some(index) = vars.get(name) {
            vec[*index] = *val;
        }
    }
    vec
}

#[derive(Debug)]
#[non_exhaustive]
pub enum LinearizationError {
    NonLinearExpression(Box<Exp>),
    DivisionByZero(Box<Exp>),
    EmptyAggregation(&'static str),
    VarAlreadyDeclared(String),
    UnimplementedExpression(Box<Exp>),
    NonBinaryLogicOperand(Box<Exp>),
    MissingFiniteBounds {
        expression: Box<Exp>,
        requirement: &'static str,
        lower: f64,
        upper: f64,
        variables: Vec<String>,
    },
    /// A special ordered set that no solver could take: a variable that is
    /// not declared, or repeated, or weights that do not order the set.
    InvalidSpecialOrderedSet {
        set: String,
        reason: String,
    },
    /// Members of a special ordered set without finite bounds, neither
    /// declared nor implied by the constraints. Every solver needs them.
    UnboundedSosMember {
        set: String,
        variables: Vec<String>,
    },
}

impl Display for LinearizationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinearizationError::NonLinearExpression(exp) => {
                write!(f, "Non linear expression: \"{}\"", exp)
            }
            LinearizationError::DivisionByZero(exp) => {
                write!(f, "Division by zero in expression: \"{}\"", exp)
            }
            LinearizationError::EmptyAggregation(kind) => {
                write!(
                    f,
                    "Numeric {} aggregation requires at least one operand",
                    kind
                )
            }
            LinearizationError::VarAlreadyDeclared(name) => {
                write!(f, "Variable \"{}\" already declared", name)
            }
            LinearizationError::UnimplementedExpression(exp) => {
                write!(f, "Unimplemented expression: \"{}\"", exp)
            }
            LinearizationError::NonBinaryLogicOperand(exp) => {
                write!(f, "Logic operands must be boolean values, got: \"{}\"", exp)
            }
            LinearizationError::MissingFiniteBounds {
                expression,
                requirement,
                lower,
                upper,
                variables,
            } => {
                let variables = if variables.is_empty() {
                    "none identified".to_string()
                } else {
                    variables.join(", ")
                };
                write!(
                    f,
                    "Cannot linearize \"{}\" in {} with derived bounds [{}, {}]. \
                     Variables without finite bounds: {}. Declare finite bounds or add \
                     constraints from which finite bounds can be inferred",
                    expression, requirement, lower, upper, variables
                )
            }
            LinearizationError::InvalidSpecialOrderedSet { set, reason } => {
                write!(f, "The special ordered set {} is invalid: {}", set, reason)
            }
            LinearizationError::UnboundedSosMember { set, variables } => {
                write!(
                    f,
                    "The members of the special ordered set {} need finite bounds, either \
                     declared or implied by the constraints, but {} {} unbounded",
                    set,
                    variables.join(", "),
                    if variables.len() == 1 { "is" } else { "are" }
                )
            }
        }
    }
}

impl std::error::Error for LinearizationError {}

/// Represents the intermediate state during expression linearization.
/// Contains a map of variables to their coefficients and a constant term (RHS).
struct LinearizationContext {
    current_vars: IndexMap<String, f64>,
    current_rhs: f64,
}

impl Default for LinearizationContext {
    fn default() -> Self {
        Self::new()
    }
}

impl LinearizationContext {
    /// Creates a new empty linearization context.
    pub fn new() -> Self {
        LinearizationContext {
            current_vars: IndexMap::new(),
            current_rhs: 0.0,
        }
    }

    /// Creates a new context with a single variable term.
    ///
    /// # Arguments
    /// * `name` - Name of the variable
    /// * `multiplier` - Coefficient for the variable
    pub fn from_var(name: String, multiplier: f64) -> Self {
        let mut context = LinearizationContext::new();
        context.add_var(name, multiplier);
        context
    }

    /// Creates a new context with only a constant term.
    ///
    /// # Arguments
    /// * `rhs` - The constant value
    pub fn from_rhs(rhs: f64) -> Self {
        let mut context = LinearizationContext::new();
        context.add_rhs(rhs);
        context
    }

    /// Adds a variable term to the context, combining coefficients if the variable already exists.
    ///
    /// # Arguments
    /// * `name` - Name of the variable
    /// * `multiplier` - Coefficient to add for the variable
    #[allow(clippy::all)]
    pub fn add_var(&mut self, name: String, multiplier: f64) {
        if self.current_vars.contains_key(&name) {
            let val = self.current_vars.get_mut(&name).unwrap();
            *val += multiplier;
        } else {
            self.current_vars.insert(name, multiplier);
        }
    }

    /// Adds another context to this one, combining like terms.
    ///
    /// # Arguments
    /// * `other` - The context to add
    pub fn merge_add(&mut self, other: LinearizationContext) {
        for (name, multiplier) in other.current_vars {
            self.add_var(name, multiplier);
        }
        self.add_rhs(other.current_rhs);
    }

    /// Subtracts another context from this one.
    ///
    /// # Arguments
    /// * `other` - The context to subtract
    pub fn merge_sub(&mut self, other: LinearizationContext) {
        for (name, multiplier) in other.current_vars {
            self.add_var(name, -multiplier);
        }
        self.add_rhs(-other.current_rhs);
    }

    /// Adds a constant term to the RHS.
    ///
    /// # Arguments
    /// * `rhs` - The constant value to add
    pub fn add_rhs(&mut self, rhs: f64) {
        self.current_rhs += rhs;
    }

    /// Returns a reference to the map of variables and their coefficients.
    pub fn vars(&self) -> &IndexMap<String, f64> {
        &self.current_vars
    }

    /// Returns the constant term (RHS).
    pub fn rhs(&self) -> f64 {
        self.current_rhs
    }

    /// Multiplies all coefficients and the RHS by a scalar value.
    ///
    /// # Arguments
    /// * `multiplier` - The scalar value to multiply by
    pub fn mul_by(&mut self, multiplier: f64) {
        for (_, val) in self.current_vars.iter_mut() {
            *val *= multiplier;
        }
        self.current_rhs *= multiplier;
    }

    /// Divides all coefficients and the RHS by a scalar value.
    ///
    /// # Arguments
    /// * `divisor` - The scalar value to divide by
    pub fn div_by(&mut self, divisor: f64) {
        for (_, val) in self.current_vars.iter_mut() {
            *val /= divisor;
        }
        self.current_rhs /= divisor;
    }
}

#[cfg(test)]
mod tests {
    use super::{Linearizer, ValueRequirement};
    use crate::math::{Comparison, VariableType};
    use crate::parser::model_transformer::{Constraint, DomainVariable, Exp};
    use crate::utils::InputSpan;
    use indexmap::IndexMap;

    #[test]
    fn value_requirements_reverse_only_through_negative_signs() {
        assert_eq!(
            ValueRequirement::PreferLower.through_scale(-2.0),
            ValueRequirement::PreferHigher
        );
        assert_eq!(
            ValueRequirement::PreferHigher.through_scale(3.0),
            ValueRequirement::PreferHigher
        );
        assert_eq!(
            ValueRequirement::Exact.through_scale(-1.0),
            ValueRequirement::Exact
        );
    }

    #[test]
    fn new_from_uses_constraint_derived_bounds() {
        let variable = || Exp::Variable("x".to_string());
        let constraints = vec![
            Constraint::new(
                variable(),
                Comparison::GreaterOrEqual,
                Exp::Number(-3.0),
                "lower".to_string(),
            ),
            Constraint::new(
                variable(),
                Comparison::LessOrEqual,
                Exp::Number(2.0),
                "upper".to_string(),
            ),
        ];
        let mut domain = IndexMap::new();
        domain.insert(
            "x".to_string(),
            DomainVariable::new(VariableType::real(), InputSpan::default()),
        );

        let mut linearizer = Linearizer::new_from(constraints, domain);
        let result = linearizer.emit_constraint(
            Exp::Abs(variable().to_box()),
            Comparison::Equal,
            Exp::Number(1.0),
            "absolute".to_string(),
        );

        assert!(result.is_ok());
    }
}
