use crate::prelude::*;
use css_ast::{
	CssTypes, DeclarationValue, FontSizeStyleValue, Length, LineHeightStyleValue, MathFunction, UnitlessZeroResolves,
	VisitMut, VisitNode,
};
use css_parse::{Declaration, format_in};

pub struct ReduceLengths<'a, 'ctx, N: NodeWithMetadata<CssMetadata>> {
	pub transformer: &'ctx Transformer<'a, CssMetadata, N, CssMinifierFeature>,
	/// The shortest zero length in the current slot: `0`, or `0q` where a unitless zero resolves to Number. `None`
	/// outside of declarations, where zero lengths are kept.
	shortest_zero: Option<&'static str>,
	/// Depth of math-function nesting (`calc()`, `min()`, etc). Inside a math function a `0px`
	/// carries its `<length>` type, whereas a unitless `0` is a `<number>`; reducing one to the
	/// other changes the calc's resolved type, so zero-length reduction is suppressed while > 0.
	math_depth: u32,
}

impl<'a, 'ctx, N> Transform<'a, 'ctx, CssMetadata, N, CssMinifierFeature> for ReduceLengths<'a, 'ctx, N>
where
	N: NodeWithMetadata<CssMetadata>,
{
	fn skips_subtree(metadata: &CssMetadata) -> bool {
		!metadata.has_value_kinds(CssTypes::Length)
	}

	fn new(transformer: &'ctx Transformer<'a, CssMetadata, N, CssMinifierFeature>) -> Self {
		Self { transformer, shortest_zero: None, math_depth: 0 }
	}
}

#[visitor]
impl<'a, 'ctx, N> VisitMut<'a> for ReduceLengths<'a, 'ctx, N>
where
	N: NodeWithMetadata<CssMetadata>,
{
	fn consider_node(&self, node: VisitNode) -> VisitFlow {
		if node.rule_subtree_metadata().is_some_and(|meta| Self::skips_subtree(&meta)) {
			return VisitFlow::SKIP_CHILDREN;
		}
		VisitFlow::DESCEND
	}

	fn enter_declaration<T: DeclarationValue<'a, CssMetadata>>(
		&mut self,
		decl: &mut Declaration<'a, T, CssMetadata>,
	) -> VisitFlow {
		self.shortest_zero = match decl.value.property_metadata().unitless_zero_resolves {
			UnitlessZeroResolves::Length => Some("0"),
			// Browsers which need a prefixed property do not support the `q` unit.
			UnitlessZeroResolves::Number if !decl.name.metadata().vendor_prefixes.is_none() => None,
			UnitlessZeroResolves::Number => Some("0q"),
		};
		VisitFlow::DESCEND
	}

	fn exit_declaration<T: DeclarationValue<'a, CssMetadata>>(&mut self, _decl: &mut Declaration<'a, T, CssMetadata>) {
		self.shortest_zero = None;
	}

	fn visit_font_size_style_value(&mut self, _value: &mut FontSizeStyleValue<'a>) {
		self.shortest_zero = Some("0");
	}

	fn visit_line_height_style_value(&mut self, _value: &mut LineHeightStyleValue<'a>) {
		self.shortest_zero = Some("0q");
	}

	fn visit_math_function<T>(&mut self, _math: &mut MathFunction<'a, T>) {
		self.math_depth += 1;
	}

	fn exit_math_function<T>(&mut self, _math: &mut MathFunction<'a, T>) {
		self.math_depth = self.math_depth.saturating_sub(1);
	}

	fn visit_length(&mut self, length: &mut Length) {
		// Inside a math function, `0px` and `0` differ in type; never reduce lengths here.
		if self.math_depth > 0 {
			return;
		}

		enum ResolvedType {
			UnitlessZero,
			UnitedZero,
			Resolved(f32),
			Unresolved,
		}

		let resolved = match length {
			Length::Zero(_) => ResolvedType::UnitlessZero,
			_ if Into::<f32>::into(*length) == 0.0 => ResolvedType::UnitedZero,
			_ => {
				if let Some(px) = length.to_px() {
					ResolvedType::Resolved(px)
				} else {
					ResolvedType::Unresolved
				}
			}
		};

		let replacement = if let Some(zero) = self.shortest_zero
			&& matches!(resolved, ResolvedType::UnitedZero | ResolvedType::Resolved(0.0))
		{
			if self.transformer.compacted_len(length) <= zero.len() {
				return;
			}
			zero
		} else if let ResolvedType::Resolved(px) = resolved
			&& px.is_finite()
			&& !matches!(length, Length::Px(_))
		{
			let Some(compacted) =
				self.transformer.compact(format_in!(in self.transformer.alloc(), "{}px", px).into_str())
			else {
				return;
			};
			if compacted.len() > self.transformer.compacted_len(length) {
				return;
			}
			compacted
		} else {
			return;
		};
		if let Some(reduced) = self.transformer.parse::<Length>(replacement) {
			self.transformer.replace(length, reduced);
		}
	}
}

#[cfg(test)]
mod tests {
	use crate::test_helpers::{assert_no_transform, assert_transform};
	use css_ast::{CssAtomSet, StyleSheet};

	#[test]
	fn test_reduce_zero_lengths() {
		assert_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"body { width: 0px; height: 0rem; margin: 0em; }",
			"body { width: 0; height: 0; margin: 0; }"
		);
	}

	#[test]
	fn test_length_shortening_guard() {
		assert_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"div { font-size: 12pt; }",
			"div { font-size: 16px; }"
		);
	}

	#[test]
	fn test_length_noop() {
		assert_no_transform!(CssMinifierFeature::ReduceLengths, CssAtomSet, StyleSheet, "body { width: 10rem; }");
	}

	#[test]
	fn test_compares_compacted_lengths() {
		assert_no_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"div { width: 0.000001in; height: 10px; }"
		);
	}

	#[test]
	fn test_unitless_zero_resolves_to_number() {
		// line-height, tab-size and flex are not safe to reduce to `0` as they're semantically different.
		assert_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"a { line-height: 0px; } b { tab-size: 0em; } c { flex: 2 0px; } d { font: 0px/0px serif; }",
			"a { line-height: 0q; } b { tab-size: 0q; } c { flex: 2 0q; } d { font: 0/0q serif; }"
		);
		// flex is safe to reduce to `0` when both numbers precede it.
		assert_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"a { flex: 2 3 0px; }",
			"a { flex: 2 3 0; }"
		);
		// Browsers which need the prefix do not support `q`.
		assert_no_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"a { -webkit-flex: 0px; -ms-flex: 1 0px; }"
		);
		// calc is not safe to reduce to `0` as it changes the return type
		assert_no_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"body { width: calc(100px - 0px); }"
		);
	}

	#[test]
	fn test_keeps_units_on_zero_outside_declarations() {
		assert_no_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"@media (min-width: 0px) { a { width: 1px; } }"
		);
		assert_no_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"@media (width >= 0em) { a { width: 1px; } }"
		);
	}

	#[test]
	fn test_unitless_zero_resolves_to_length() {
		assert_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"div { width: 0px; }",
			"div { width: 0; }"
		);
	}

	#[test]
	fn reduces_lengths_in_rules_nested_in_rules_without_lengths() {
		assert_transform!(
			CssMinifierFeature::ReduceLengths,
			CssAtomSet,
			StyleSheet,
			"div { color: red; & span { width: 0px; } }",
			"div { color: red; & span { width: 0; } }"
		);
	}
}
