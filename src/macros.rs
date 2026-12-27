//! Public macros for constructing option structs without relying on struct literal syntax.
//!
//! These macros exist to keep call sites ergonomic while allowing the crate to evolve
//! its option structs over time (e.g., adding fields) without forcing breaking changes.

/// Construct [`crate::Options`] from `Default` and a list of field assignments.
///
/// For defaults closer to `serde_yaml` 0.9, use [`crate::serde_yaml!`].
///
/// A literal `emit_comments: true` requires the `comments` feature at compile time,
/// and a literal `angle_conversions: true` requires `robotics`. For other
/// expressions the deserializer checks the resulting value before reading the input.
///
/// Example:
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// use serde_saphyr::options::DuplicateKeyPolicy;
///
/// let options = serde_saphyr::options! {
///     duplicate_keys: DuplicateKeyPolicy::LastWins,
///     strict_booleans: true,
/// };
/// # }
/// ```
#[cfg(feature = "deserialize")]
#[macro_export]
macro_rules! options {
    ( $( $tt:tt )* ) => {{
        let mut opt = $crate::Options::default();
        $crate::__serde_saphyr_options_apply!(opt, $( $tt )*);
        opt
    }};
}

#[cfg(not(feature = "deserialize"))]
#[macro_export]
macro_rules! options {
    ( $( $tt:tt )* ) => {
        compile_error!("serde-saphyr `options!` requires feature `deserialize`");
    };
}

/// Construct [`crate::Options`] for migration from `serde_yaml` 0.9.
///
/// Accepts the same field assignments and feature checks as [`crate::options!`].
/// Your assignments override the preset. The budget, budget scope, alias limits,
/// comment capture and error snippets come from [`crate::Options::default`].
///
/// Duplicate entries reach the Serde visitor and `<<` stays an ordinary key.
/// Untyped scalars such as `yes`, `0755`, `1_000` and `0XFF` stay strings.
/// Non-finite floats reach the visitor, so `serde_json::Value` converts them
/// to null. String targets keep plain null spellings and `!!binary` text.
/// Structs accept tagged field names. Document streams retain explicit empty
/// and null documents.
///
/// Direct [`crate::Binary`] fields decode normally. For buffered fields in
/// flattened structs or enums, use `serde_yaml! { ignore_binary_tag_for_string: false }`
/// so Serde receives bytes and can distinguish them from untagged text.
///
/// This is an approximation. For example, generic values preserve a local
/// tag such as `!Add 5` as a one-entry map `{"Add": 5}` instead of calling
/// Serde's `visit_enum`.
///
/// ```rust
/// use serde_saphyr::{DuplicateKeyPolicy, from_str_with_options, serde_yaml};
///
/// let values: Vec<String> = from_str_with_options("[null, ~]", serde_yaml!()).unwrap();
/// assert_eq!(values, ["null", "~"]);
///
/// let opts = serde_yaml! { duplicate_keys: DuplicateKeyPolicy::Error };
/// assert!(from_str_with_options::<serde_json::Value>("a: 1\na: 2", opts).is_err());
/// ```
#[cfg(feature = "deserialize")]
#[macro_export]
macro_rules! serde_yaml {
    ( $( $tt:tt )* ) => {
        $crate::options! {
            duplicate_keys: $crate::DuplicateKeyPolicy::PassThrough,
            merge_keys: $crate::MergeKeyPolicy::AsOrdinary,
            strict_booleans: true,
            leading_zero_numbers_as_strings: true,
            allow_numeric_underscores: false,
            lowercase_radix_prefixes_only: true,
            non_finite_float_policy: $crate::NonFiniteFloatPolicy::PassThrough,
            null_as_string: true,
            ignore_binary_tag_for_string: true,
            reject_tagged_field_names: false,
            local_tags_as_maps: true,
            skip_null_documents: false,
            bom_inside_document_as_content: true,
            block_scalar_indent_at_least_one: true,
            $( $tt )*
        }
    };
}

#[cfg(not(feature = "deserialize"))]
#[macro_export]
macro_rules! serde_yaml {
    ( $( $tt:tt )* ) => {
        compile_error!("serde-saphyr `serde_yaml!` requires feature `deserialize`");
    };
}

// Select the definition in this crate. A cfg in the expansion would test
// the downstream crate's features instead of serde-saphyr's.
#[doc(hidden)]
#[cfg(feature = "robotics")]
#[macro_export]
macro_rules! __serde_saphyr_enable_angle_conversions {
    () => {
        true
    };
}

#[doc(hidden)]
#[cfg(not(feature = "robotics"))]
#[macro_export]
macro_rules! __serde_saphyr_enable_angle_conversions {
    () => {
        compile_error!("angle_conversions: true requires the serde-saphyr `robotics` feature")
    };
}

#[doc(hidden)]
#[cfg(feature = "comments")]
#[macro_export]
macro_rules! __serde_saphyr_enable_comments {
    () => {
        true
    };
}

#[doc(hidden)]
#[cfg(not(feature = "comments"))]
#[macro_export]
macro_rules! __serde_saphyr_enable_comments {
    () => {
        compile_error!("emit_comments: true requires the serde-saphyr `comments` feature")
    };
}

/// Implementation detail for [`options!`].
///
/// This is `#[macro_export]` so that `$crate::...` can resolve it from expansions in
/// downstream crates.
#[doc(hidden)]
#[macro_export]
macro_rules! __serde_saphyr_options_apply {
    // End.
    ($opt:ident,) => {};
    ($opt:ident) => {};

    ($opt:ident, angle_conversions : true $(, $($rest:tt)*)? ) => {{
        $opt.angle_conversions = $crate::__serde_saphyr_enable_angle_conversions!();
        $( $crate::__serde_saphyr_options_apply!($opt, $($rest)*); )?
    }};

    ($opt:ident, emit_comments : true $(, $($rest:tt)*)? ) => {{
        $opt.emit_comments = $crate::__serde_saphyr_enable_comments!();
        $( $crate::__serde_saphyr_options_apply!($opt, $($rest)*); )?
    }};

    // Generic field assignment.
    ($opt:ident, $field:ident : $value:expr $(, $($rest:tt)*)? ) => {{
        $opt.$field = $value;
        $( $crate::__serde_saphyr_options_apply!($opt, $($rest)*); )?
    }};
}

/// Construct [`crate::SerializerOptions`] from `Default` and a list of field assignments.
///
/// Example:
///
/// ```rust
/// # #[cfg(feature = "serialize")]
/// # {
/// let opts = serde_saphyr::ser_options! {
///     indent_step: 4,
///     quote_all: true,
/// };
/// # }
/// ```
#[cfg(feature = "serialize")]
#[macro_export]
macro_rules! ser_options {
    ( $( $tt:tt )* ) => {{
        let mut opt = $crate::SerializerOptions::default();
        $crate::__serde_saphyr_serializer_options_apply!(opt, $( $tt )*);
        opt
    }};
}

#[cfg(not(feature = "serialize"))]
#[macro_export]
macro_rules! ser_options {
    ( $( $tt:tt )* ) => {
        compile_error!("serde-saphyr `ser_options!` requires feature `serialize`");
    };
}

/// Construct `Some([``crate::Budget``])` from `Default` and a list of field assignments.
///
/// This macro returns `Some(Budget)` (instead of just `Budget`) so it can be embedded
/// directly inside [`crate::options!`] as the value for `Options::budget`.
///
/// Example:
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// let options = serde_saphyr::options! {
///     budget: serde_saphyr::budget! {
///         max_nodes: 30,
///     },
/// };
/// # }
/// ```
#[cfg(feature = "deserialize")]
#[macro_export]
macro_rules! budget {
    ( $( $field:ident : $value:expr ),* $(,)? ) => {{
        let mut b = $crate::Budget::default();
        $(
            b.$field = $value;
        )*
        Some(b)
    }};
}

#[cfg(not(feature = "deserialize"))]
#[macro_export]
macro_rules! budget {
    ( $( $field:ident : $value:expr ),* $(,)? ) => {
        compile_error!("serde-saphyr `budget!` requires feature `deserialize`");
    };
}

/// Construct [`crate::options::AliasLimits`] from `Default` and a list of field assignments.
///
/// This macro returns `AliasLimits` directly so it can be embedded inside
/// [`crate::options!`] as the value for `Options::alias_limits`.
///
/// Example:
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// let options = serde_saphyr::options! {
///     alias_limits: serde_saphyr::alias_limits! {
///         max_replay_stack_depth: 16,
///     },
/// };
/// # let _ = options;
/// # }
/// ```
#[cfg(feature = "deserialize")]
#[macro_export]
macro_rules! alias_limits {
    ( $( $field:ident : $value:expr ),* $(,)? ) => {{
        let mut limits = $crate::options::AliasLimits::default();
        $(
            limits.$field = $value;
        )*
        limits
    }};
}

#[cfg(not(feature = "deserialize"))]
#[macro_export]
macro_rules! alias_limits {
    ( $( $field:ident : $value:expr ),* $(,)? ) => {
        compile_error!("serde-saphyr `alias_limits!` requires feature `deserialize`");
    };
}

/// Construct [`crate::RenderOptions`] from defaults and a list of field assignments.
///
/// This macro exists to keep call sites ergonomic while allowing `RenderOptions` to evolve
/// over time (e.g., adding fields) without forcing downstream crates to use struct literal
/// syntax.
///
/// Defaults:
/// - `formatter`: the built-in developer formatter (`DefaultMessageFormatter`)
/// - `snippets`: [`crate::SnippetMode::Auto`]
///
/// Example:
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// use serde_saphyr::{SnippetMode, UserMessageFormatter};
///
/// let user = UserMessageFormatter;
/// let opts = serde_saphyr::render_options! {
///     formatter: &user,
/// };
/// # }
/// ```
#[cfg(feature = "deserialize")]
#[macro_export]
macro_rules! render_options {
    ( $( $field:ident : $value:expr ),* $(,)? ) => {{
        let mut opt = $crate::RenderOptions::default();
        $(
            {
                opt.$field = $value;
            }
        )*
        opt
    }};
}

#[cfg(not(feature = "deserialize"))]
#[macro_export]
macro_rules! render_options {
    ( $( $tt:tt )* ) => {
        compile_error!("serde-saphyr `render_options!` requires feature `deserialize`");
    };
}

/// Implementation detail for [`ser_options!`].
///
/// This is `#[macro_export]` so that `$crate::...` can resolve it from expansions in
/// downstream crates.
#[doc(hidden)]
#[macro_export]
macro_rules! __serde_saphyr_serializer_options_apply {
    // End.
    ($opt:ident,) => {};
    ($opt:ident) => {};

    // Special-case indent_step when the value is a literal: enforce at compile time.
    ($opt:ident, indent_step : $value:literal $(, $($rest:tt)*)? ) => {{
        const _: () = {
            // Keep the limit aligned with SerializerOptions' runtime validation.
            if !($value > 0 && $value <= 64) {
                panic!("`indent_step` must be in the range 1..=64");
            }
        };
        $opt.indent_step = $value;
        $( $crate::__serde_saphyr_serializer_options_apply!($opt, $($rest)*); )?
    }};

    // indent_step for non-const expressions: allow compilation; runtime validation will apply.
    ($opt:ident, indent_step : $value:expr $(, $($rest:tt)*)? ) => {{
        $opt.indent_step = $value;
        $( $crate::__serde_saphyr_serializer_options_apply!($opt, $($rest)*); )?
    }};

    // Generic field assignment.
    ($opt:ident, $field:ident : $value:expr $(, $($rest:tt)*)? ) => {{
        $opt.$field = $value;
        $( $crate::__serde_saphyr_serializer_options_apply!($opt, $($rest)*); )?
    }};
}

// NOTE: `serializer_options!` intentionally removed; `ser_options!` is the canonical macro.
