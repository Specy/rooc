#[allow(unused_imports)]
use crate::prelude::*;
use core::fmt;
use serde::Serialize;

use crate::domain_declaration::Variable;
use crate::math::SosKind;
use crate::parser::il::il_exp::PreExp;
use crate::parser::il::iterable_set::IterableSet;
use crate::parser::model_transformer::TransformError;
use crate::primitives::PrimitiveKind;
use crate::traits::ToLatex;
use crate::type_checker::type_checker_context::{
    FunctionContext, TypeCheckable, TypeCheckerContext, WithType,
};
use crate::utils::{InputSpan, Spanned};

/// The members of a special ordered set as they are written in the source.
#[derive(Debug, Serialize, Clone)]
#[serde(tag = "type", content = "value")]
pub enum PreSosMembers {
    /// An explicit list of members, like `sos1 { x, y, z }`.
    List(Vec<PreExp>),
    /// One member for each iteration of a scope, like
    /// `sos2(i in 0..n) { t[i] * l_i }`. The whole scope forms a single set.
    Scoped {
        /// The iteration that produces the members
        iteration: Vec<IterableSet>,
        /// The member written once and evaluated at every iteration
        template: PreExp,
    },
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
const IPreSosConstraint: &'static str = r#"
export type SerializedPreSosMembers = {
    type: "List",
    value: SerializedPreExp[]
} | {
    type: "Scoped",
    value: {
        iteration: SerializedIterableSet[],
        template: SerializedPreExp,
    }
}
export type SerializedPreSosConstraint = {
    name_exp: SerializedSpanned<
        { type: "Variable", value: string } |
        { type: "CompoundVariable", value: SerializedCompoundVariable }
    > | null,
    kind: { type: "Sos1" | "Sos2" },
    members: SerializedPreSosMembers,
    iteration: SerializedIterableSet[],
    span: InputSpan,
}
"#;

/// A special ordered set constraint as written in the source, before its
/// iterations are expanded.
///
/// Each member is a variable, optionally multiplied by a constant that is its
/// weight. A trailing `for` produces one set per iteration, while the members
/// of a scoped set (`sos2(i in 0..n) { ... }`) all belong to one set.
#[derive(Debug, Serialize, Clone)]
pub struct PreSosConstraint {
    /// Expression that evaluates the name of this set
    pub name_exp: Option<Spanned<Variable>>,
    /// Whether this is a type 1 or a type 2 set
    pub kind: SosKind,
    /// The members of the set
    pub members: PreSosMembers,
    /// Iteration sets of a trailing `for`, one set is made per iteration
    pub iteration: Vec<IterableSet>,
    /// Source location information
    pub span: InputSpan,
}

impl PreSosConstraint {
    /// Creates a new special ordered set constraint.
    ///
    /// # Arguments
    /// * `name_exp` - The expression that evaluates the name of this set
    /// * `kind` - Whether this is a type 1 or a type 2 set
    /// * `members` - The members as written in the source
    /// * `iteration` - Iteration sets of a trailing `for`
    /// * `span` - Source location information
    pub fn new(
        name_exp: Option<Spanned<Variable>>,
        kind: SosKind,
        members: PreSosMembers,
        iteration: Vec<IterableSet>,
        span: InputSpan,
    ) -> Self {
        Self {
            name_exp,
            kind,
            members,
            iteration,
            span,
        }
    }

    /// Checks that each member is numeric, inside the scope of a scoped set.
    fn type_check_members(
        &self,
        context: &mut TypeCheckerContext,
        fn_context: &FunctionContext,
    ) -> Result<(), TransformError> {
        match &self.members {
            PreSosMembers::List(members) => {
                for member in members {
                    type_check_member(member, context, fn_context)?;
                }
                Ok(())
            }
            PreSosMembers::Scoped {
                iteration,
                template,
            } => {
                declare_iteration(iteration, context, fn_context)?;
                let result = type_check_member(template, context, fn_context);
                for _ in iteration {
                    context.pop_scope()?;
                }
                result
            }
        }
    }
}

/// Opens one scope per iteration set and declares its variables in it.
fn declare_iteration(
    iteration: &[IterableSet],
    context: &mut TypeCheckerContext,
    fn_context: &FunctionContext,
) -> Result<(), TransformError> {
    for iter in iteration {
        iter.iterator
            .type_check(context, fn_context)
            .map_err(|e| e.add_span(iter.iterator.span()))?;
        context.add_scope();
        let types = iter.variable_types(context, fn_context)?;
        for (name, t) in types {
            context.add_token_type(t, name.span().clone(), Some(name.value().clone()))?;
        }
    }
    Ok(())
}

fn type_check_member(
    member: &PreExp,
    context: &mut TypeCheckerContext,
    fn_context: &FunctionContext,
) -> Result<(), TransformError> {
    member.type_check(context, fn_context)?;
    let member_type = member.get_type(context, fn_context);
    if !member_type.is_numeric() && !member_type.is_any() {
        return Err(TransformError::from_wrong_type(
            PrimitiveKind::Number,
            member_type,
            member.span().clone(),
        ));
    }
    Ok(())
}

impl TypeCheckable for PreSosConstraint {
    fn type_check(
        &self,
        context: &mut TypeCheckerContext,
        fn_context: &FunctionContext,
    ) -> Result<(), TransformError> {
        declare_iteration(&self.iteration, context, fn_context)?;
        let mut result = self.type_check_members(context, fn_context);
        if result.is_ok()
            && let Some(name_exp) = &self.name_exp
        {
            result = match name_exp.value() {
                Variable::CompoundVariable(c) => {
                    context.check_compound_variable(&c.indexes, fn_context)
                }
                Variable::Variable(_) => Ok(()),
            };
        }
        for _ in &self.iteration {
            context.pop_scope()?;
        }
        result.map_err(|e| e.add_span(&self.span))
    }

    fn populate_token_type_map(
        &self,
        context: &mut TypeCheckerContext,
        fn_context: &FunctionContext,
    ) {
        for iter in &self.iteration {
            context.add_scope();
            iter.populate_token_type_map(context, fn_context);
        }
        match &self.members {
            PreSosMembers::List(members) => {
                for member in members {
                    member.populate_token_type_map(context, fn_context);
                }
            }
            PreSosMembers::Scoped {
                iteration,
                template,
            } => {
                for iter in iteration {
                    context.add_scope();
                    iter.populate_token_type_map(context, fn_context);
                }
                template.populate_token_type_map(context, fn_context);
                for _ in iteration {
                    let _ = context.pop_scope();
                }
            }
        }
        for _ in &self.iteration {
            let _ = context.pop_scope();
        }
    }
}

impl ToLatex for PreSosConstraint {
    fn to_latex(&self) -> String {
        let kind = format!("\\text{{{}}}", self.kind);
        let body = match &self.members {
            PreSosMembers::List(members) => format!(
                "{}\\left\\{{ {} \\right\\}} \\ &",
                kind,
                members
                    .iter()
                    .map(|m| m.to_latex())
                    .collect::<Vec<String>>()
                    .join(",\\ ")
            ),
            PreSosMembers::Scoped {
                iteration,
                template,
            } => format!(
                "{}_{{{}}}\\left\\{{ {} \\right\\}} \\ &",
                kind,
                iteration
                    .iter()
                    .map(|i| i.to_latex())
                    .collect::<Vec<String>>()
                    .join(",\\ "),
                template.to_latex()
            ),
        };
        let iterations = self
            .iteration
            .iter()
            .map(|i| format!("\\forall{{{}}}", i.to_latex()))
            .collect::<Vec<String>>();
        if iterations.is_empty() {
            body
        } else {
            format!("{} \\qquad {}", body, iterations.join(",\\"))
        }
    }
}

/// Writes `sos1 { a, b }`, or `sos1 {}` for a set without members.
pub(crate) fn write_sos_body(
    f: &mut fmt::Formatter<'_>,
    kind: SosKind,
    members: &[String],
) -> fmt::Result {
    if members.is_empty() {
        write!(f, "{} {{}}", kind)
    } else {
        write!(f, "{} {{ {} }}", kind, members.join(", "))
    }
}

/// Joins iteration sets the way they are written in the source.
fn iteration_to_string(iteration: &[IterableSet]) -> String {
    iteration
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<String>>()
        .join(", ")
}

impl fmt::Display for PreSosConstraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(name) = &self.name_exp {
            write!(f, "{}: ", name.value())?;
        }
        match &self.members {
            PreSosMembers::List(members) => write_sos_body(
                f,
                self.kind,
                &members.iter().map(|m| m.to_string()).collect::<Vec<_>>(),
            )?,
            PreSosMembers::Scoped {
                iteration,
                template,
            } => write!(
                f,
                "{}({}) {{ {} }}",
                self.kind,
                iteration_to_string(iteration),
                template
            )?,
        }
        if !self.iteration.is_empty() {
            write!(f, " for {}", iteration_to_string(&self.iteration))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::parser::pre_model::parse_problem_source;
    use crate::traits::ToLatex;

    #[test]
    fn sets_are_written_in_latex() {
        let parsed = parse_problem_source(
            "min 0\ns.t.\n    sos1 { x, y } for k in 0..2\n    sos2(i in 0..3) { l_i }\ndefine\n    x, y as Real\n    l_i as Real for i in 0..3",
        )
        .unwrap();
        let latex = parsed.to_latex();
        assert!(
            latex.contains("\\text{sos1}\\left\\{ x,\\ y \\right\\} \\ &"),
            "got: {latex}"
        );
        assert!(latex.contains("\\forall{k \\in"), "got: {latex}");
        assert!(latex.contains("\\text{sos2}_{i \\in"), "got: {latex}");
    }
}
