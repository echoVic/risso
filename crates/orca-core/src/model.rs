use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::ModelRuntimeConfig;
use crate::subagent_types::SubagentType;

pub const FLASH_MODEL: &str = "deepseek-flash";
pub const LEGACY_FLASH_MODEL: &str = "deepseek-v4-flash";
pub const LEGACY_VISION_MODEL: &str = "deepseek-v4-flash-vision-exp";
/// Model used for image understanding. DeepSeek-V4.1-Flash is multimodal.
pub const VISION_MODEL: &str = FLASH_MODEL;
pub const PRO_MODEL: &str = "deepseek-v4-pro";
pub const AUTO_MODEL: &str = "auto";

/// A price in US dollars per million tokens: finite and in 0..=10,000, so two
/// prices compare like integers do.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct UsdPerMillion(f64);

impl Eq for UsdPerMillion {}

impl UsdPerMillion {
    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && (0.0..=10_000.0).contains(&value)).then_some(Self(value))
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for UsdPerMillion {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = f64::deserialize(deserializer)?;
        Self::new(value).ok_or_else(|| {
            serde::de::Error::custom(
                "a price must be a finite number between 0 and 10,000 US dollars per million tokens",
            )
        })
    }
}

/// `[models."<name>".pricing]`: fixed prices that replace DeepSeek's published
/// ones for this model, at every hour.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPriceOverride {
    pub input_cache_miss: UsdPerMillion,
    pub input_cache_hit: UsdPerMillion,
    pub output: UsdPerMillion,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ModelDefinition {
    #[serde(default)]
    pub supports_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPriceOverride>,
    /// Tokens this model's context window holds, in place of
    /// `[model_runtime] context_window`: at least
    /// [`MIN_MODEL_CONTEXT_WINDOW`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_context_window"
    )]
    pub context_window: Option<usize>,
    /// Reply tokens each request to this model reserves, in place of
    /// `[model_runtime] max_output_tokens`: within
    /// [`ModelRuntimeConfig::MIN_OUTPUT_TOKENS`] and
    /// [`ModelRuntimeConfig::MAX_OUTPUT_TOKENS`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_max_output_tokens"
    )]
    pub max_output_tokens: Option<usize>,
}

/// The smallest `[models."<name>"] context_window` Risso accepts. The
/// request prefix (system prompt and tools) is about 10K tokens and every
/// request keeps an 8K-token margin and a reply; in a smaller window,
/// compaction cannot bring the conversation under its target.
pub const MIN_MODEL_CONTEXT_WINDOW: usize = 32_768;

fn deserialize_context_window<'de, D>(deserializer: D) -> Result<Option<usize>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_token_count(
        deserializer,
        MIN_MODEL_CONTEXT_WINDOW..=usize::MAX,
        "at least 32768 tokens",
    )
}

fn deserialize_max_output_tokens<'de, D>(deserializer: D) -> Result<Option<usize>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_token_count(
        deserializer,
        ModelRuntimeConfig::MIN_OUTPUT_TOKENS..=ModelRuntimeConfig::MAX_OUTPUT_TOKENS,
        "16384 to 384000 tokens",
    )
}

/// A token count in `range`. The error says what was expected, which is all
/// a config error shows (see `config::error_text`).
fn deserialize_token_count<'de, D>(
    deserializer: D,
    range: std::ops::RangeInclusive<usize>,
    expected: &'static str,
) -> Result<Option<usize>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct TokenCount {
        range: std::ops::RangeInclusive<usize>,
        expected: &'static str,
    }

    impl serde::de::Visitor<'_> for TokenCount {
        type Value = usize;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str(self.expected)
        }

        fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<usize, E> {
            match u64::try_from(value) {
                Ok(value) => self.visit_u64(value),
                Err(_) => Err(E::invalid_value(
                    serde::de::Unexpected::Signed(value),
                    &self,
                )),
            }
        }

        fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<usize, E> {
            usize::try_from(value)
                .ok()
                .filter(|count| self.range.contains(count))
                .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Unsigned(value), &self))
        }
    }

    deserializer
        .deserialize_any(TokenCount { range, expected })
        .map(Some)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelSelection {
    value: Option<String>,
    models: BTreeMap<String, ModelDefinition>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRouteReason {
    Explicit,
    /// Emitted by releases before the default moved to deepseek-flash; kept so
    /// stored JSONL events still deserialize.
    DefaultPro,
    DefaultFlash,
    SubagentType,
    SubagentOverride,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageRouteDecision {
    /// No image-bearing conversation content needs special handling.
    None,
    /// The selected model receives the original image blocks.
    Direct,
    /// A vision model describes images before the selected text model runs.
    DescribeThenContinue,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelRouteDecision {
    pub requested_model: Option<String>,
    pub actual_model: String,
    pub reason: ModelRouteReason,
    pub image_route: ImageRouteDecision,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct ModelRouteContext<'a> {
    pub subagent_type: &'a SubagentType,
    pub subagent_model: Option<&'a str>,
    pub has_images: bool,
}

impl ModelSelection {
    pub fn parse(value: Option<String>) -> Result<Self, String> {
        Self::parse_with_models(value, BTreeMap::new())
    }

    pub fn parse_with_models(
        value: Option<String>,
        models: BTreeMap<String, ModelDefinition>,
    ) -> Result<Self, String> {
        if let Some(model) = value.as_deref() {
            validate_model(model)?;
        }
        let value = value.map(|model| canonical_model_name(&model).to_string());
        let mut canonical_models = BTreeMap::new();
        for (model, definition) in models {
            validate_model(&model)?;
            let canonical = canonical_model_name(&model).to_string();
            if let Some(existing) = canonical_models.get(&canonical)
                && existing != &definition
            {
                return Err(format!(
                    "conflicting model definitions for aliases of '{canonical}'"
                ));
            }
            canonical_models.insert(canonical, definition);
        }
        Ok(Self {
            value,
            models: canonical_models,
        })
    }

    pub fn from_unchecked(value: Option<String>) -> Self {
        Self {
            value: value.map(|model| canonical_model_name(&model).to_string()),
            models: BTreeMap::new(),
        }
    }

    pub fn with_value(&self, value: Option<String>) -> Result<Self, String> {
        if let Some(model) = value.as_deref() {
            validate_model(model)?;
        }
        Ok(self.with_value_unchecked(value))
    }

    pub fn with_value_unchecked(&self, value: Option<String>) -> Self {
        Self {
            value: value.map(|model| canonical_model_name(&model).to_string()),
            models: self.models.clone(),
        }
    }

    pub fn as_option(&self) -> Option<String> {
        self.value.clone()
    }

    pub fn as_deref(&self) -> Option<&str> {
        match self.value.as_deref() {
            Some(AUTO_MODEL) | None => None,
            other => other,
        }
    }

    pub fn as_history_value(&self) -> Option<String> {
        Some(self.display_name().to_string())
    }

    pub fn display_name(&self) -> &str {
        self.value.as_deref().unwrap_or(AUTO_MODEL)
    }

    pub fn with_subagent_override(&self, model: Option<String>) -> Self {
        match model.as_deref() {
            Some(AUTO_MODEL) | None => self.clone(),
            Some(_) => self.with_value_unchecked(model),
        }
    }

    pub fn supports_images(&self, model: &str) -> bool {
        let model = canonical_model_name(model);
        self.models
            .get(model)
            .and_then(|definition| definition.supports_images)
            .or_else(|| builtin_model_definition(model).supports_images)
            .unwrap_or(false)
    }

    /// The model the main conversation's requests go to: the selected
    /// model, or `deepseek-flash` for `auto`.
    pub fn routed_model(&self) -> &str {
        match self.value.as_deref() {
            Some(AUTO_MODEL) | None => FLASH_MODEL,
            Some(model) => model,
        }
    }

    /// The model-runtime settings for requests to `model`: the
    /// `context_window` and `max_output_tokens` of its `[models."<name>"]`
    /// table where set, and `global`'s otherwise. Unset values mean the
    /// built-in defaults.
    pub fn runtime_for(&self, model: &str, global: &ModelRuntimeConfig) -> ModelRuntimeConfig {
        let Some(definition) = self.models.get(canonical_model_name(model)) else {
            return *global;
        };
        ModelRuntimeConfig {
            context_window: definition.context_window.or(global.context_window),
            max_output_tokens: definition.max_output_tokens.or(global.max_output_tokens),
            ..*global
        }
    }

    /// Fixed prices from `[models."<name>".pricing]`, by canonical model name.
    pub fn price_overrides(&self) -> BTreeMap<String, ModelPriceOverride> {
        self.models
            .iter()
            .filter_map(|(model, definition)| {
                definition.pricing.map(|pricing| (model.clone(), pricing))
            })
            .collect()
    }

    pub fn route(&self, context: ModelRouteContext<'_>) -> ModelRouteDecision {
        let (actual_model, reason) = if let Some(override_model) = context.subagent_model {
            (
                canonical_model_name(override_model).to_string(),
                ModelRouteReason::SubagentOverride,
            )
        } else {
            match self.value.as_deref() {
                Some(AUTO_MODEL) | None => {
                    (FLASH_MODEL.to_string(), ModelRouteReason::DefaultFlash)
                }
                Some(model) => (model.to_string(), ModelRouteReason::Explicit),
            }
        };
        let image_route = if !context.has_images {
            ImageRouteDecision::None
        } else if self.supports_images(&actual_model) {
            ImageRouteDecision::Direct
        } else {
            ImageRouteDecision::DescribeThenContinue
        };
        ModelRouteDecision {
            requested_model: self.value.clone(),
            actual_model,
            reason,
            image_route,
        }
    }
}

pub fn builtin_model_definition(model: &str) -> ModelDefinition {
    let supports_images = match canonical_model_name(model) {
        FLASH_MODEL => Some(true),
        AUTO_MODEL | PRO_MODEL => Some(false),
        _ => None,
    };
    ModelDefinition {
        supports_images,
        ..ModelDefinition::default()
    }
}

/// Whether `model`, the routed model a request goes to, may receive images
/// inside tool messages. Only `deepseek-flash` may (`auto` has already
/// resolved to it by then).
///
/// Spike 1 verified in-tool images on DeepSeek's API for `deepseek-flash`
/// only. A custom model declared `supports_images = true` can see the images a
/// user attaches, but OpenAI-compatible Chat Completions endpoints reject
/// image parts in `tool` messages, so once a tool returned an image every
/// request would fail. Such models get a note in place of tool images.
pub fn accepts_tool_images(model: &str) -> bool {
    canonical_model_name(model) == FLASH_MODEL
}

/// Model used for auxiliary/background tasks (compaction, memory extraction).
/// Always returns the cheapest model to minimize cost on utility work.
pub fn auxiliary_model() -> &'static str {
    FLASH_MODEL
}

pub fn validate_model(model: &str) -> Result<(), String> {
    if model.is_empty() {
        return Err("model must not be empty".to_string());
    }
    if model.trim() != model {
        return Err("model must not have leading or trailing whitespace".to_string());
    }
    if model.chars().any(char::is_control) {
        return Err("model must not contain control characters".to_string());
    }
    Ok(())
}

/// Resolve retired first-party names to the current API model identifier.
///
/// DeepSeek still accepts the aliases at the API boundary, but normalizing
/// here keeps persisted settings, cache identities, usage accounting, and UI
/// state on one canonical model name.
pub fn canonical_model_name(model: &str) -> &str {
    match model {
        LEGACY_FLASH_MODEL | LEGACY_VISION_MODEL => FLASH_MODEL,
        _ => model,
    }
}

/// Stable first-party presets shown by interactive model selectors.
///
/// Other provider model IDs remain valid and can be supplied through config,
/// environment variables, CLI flags, or slash commands.
pub fn preset_models() -> &'static [&'static str] {
    &[AUTO_MODEL, FLASH_MODEL, PRO_MODEL]
}

pub fn max_context_tokens(_model: Option<&str>) -> usize {
    1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> ModelRouteContext<'static> {
        ModelRouteContext {
            subagent_type: &SubagentType::General,
            subagent_model: None,
            has_images: false,
        }
    }

    #[test]
    fn auto_defaults_to_flash() {
        let selection = ModelSelection::parse(None).unwrap();
        let decision = selection.route(context());
        assert_eq!(decision.actual_model, FLASH_MODEL);
        assert_eq!(decision.reason, ModelRouteReason::DefaultFlash);
    }

    #[test]
    fn explicit_flash_stays_flash() {
        let selection = ModelSelection::parse(Some(FLASH_MODEL.to_string())).unwrap();
        let decision = selection.route(context());
        assert_eq!(decision.actual_model, FLASH_MODEL);
        assert_eq!(decision.reason, ModelRouteReason::Explicit);
    }

    #[test]
    fn explicit_pro_stays_pro() {
        let selection = ModelSelection::parse(Some(PRO_MODEL.to_string())).unwrap();
        let decision = selection.route(context());
        assert_eq!(decision.actual_model, PRO_MODEL);
        assert_eq!(decision.reason, ModelRouteReason::Explicit);
    }

    #[test]
    fn legacy_vision_alias_routes_to_canonical_flash() {
        let selection = ModelSelection::parse(Some(LEGACY_VISION_MODEL.to_string())).unwrap();
        let decision = selection.route(context());
        assert_eq!(selection.display_name(), FLASH_MODEL);
        assert_eq!(decision.requested_model.as_deref(), Some(FLASH_MODEL));
        assert_eq!(decision.actual_model, FLASH_MODEL);
        assert_eq!(decision.reason, ModelRouteReason::Explicit);
    }

    #[test]
    fn legacy_flash_alias_routes_to_canonical_flash() {
        let selection = ModelSelection::parse(Some(LEGACY_FLASH_MODEL.to_string())).unwrap();
        let decision = selection.route(context());
        assert_eq!(selection.display_name(), FLASH_MODEL);
        assert_eq!(decision.actual_model, FLASH_MODEL);
    }

    #[test]
    fn subagent_model_override_wins() {
        let selection = ModelSelection::parse(None).unwrap();
        let ctx = ModelRouteContext {
            subagent_type: &SubagentType::General,
            subagent_model: Some(FLASH_MODEL),
            has_images: false,
        };
        let decision = selection.route(ctx);
        assert_eq!(decision.actual_model, FLASH_MODEL);
        assert_eq!(decision.reason, ModelRouteReason::SubagentOverride);
    }

    #[test]
    fn images_use_builtin_model_capabilities_by_default() {
        let mut ctx = context();
        ctx.has_images = true;

        let auto = ModelSelection::parse(None).unwrap().route(ctx.clone());
        assert_eq!(auto.actual_model, FLASH_MODEL);
        assert_eq!(auto.image_route, ImageRouteDecision::Direct);

        let pro = ModelSelection::parse(Some(PRO_MODEL.to_string()))
            .unwrap()
            .route(ctx.clone());
        assert_eq!(pro.image_route, ImageRouteDecision::DescribeThenContinue);

        let flash = ModelSelection::parse(Some(FLASH_MODEL.to_string()))
            .unwrap()
            .route(ctx);
        assert_eq!(flash.image_route, ImageRouteDecision::Direct);
    }

    #[test]
    fn configured_model_capabilities_control_image_routing() {
        let custom_model = "deepseek-v4.1-flash-expires-on-0910";
        let mut models = BTreeMap::new();
        models.insert(
            custom_model.to_string(),
            ModelDefinition {
                supports_images: Some(true),
                ..ModelDefinition::default()
            },
        );
        models.insert(
            FLASH_MODEL.to_string(),
            ModelDefinition {
                supports_images: Some(false),
                ..ModelDefinition::default()
            },
        );
        let mut ctx = context();
        ctx.has_images = true;

        let custom =
            ModelSelection::parse_with_models(Some(custom_model.to_string()), models.clone())
                .unwrap()
                .route(ctx.clone());
        assert_eq!(custom.image_route, ImageRouteDecision::Direct);

        let overridden_builtin =
            ModelSelection::parse_with_models(Some(LEGACY_VISION_MODEL.to_string()), models)
                .unwrap()
                .route(ctx);
        assert_eq!(
            overridden_builtin.image_route,
            ImageRouteDecision::DescribeThenContinue
        );
    }

    #[test]
    fn changing_selection_preserves_model_definitions() {
        let custom_model = "vendor/multimodal";
        let mut models = BTreeMap::new();
        models.insert(
            custom_model.to_string(),
            ModelDefinition {
                supports_images: Some(true),
                ..ModelDefinition::default()
            },
        );
        let selection = ModelSelection::parse_with_models(None, models)
            .unwrap()
            .with_value(Some(custom_model.to_string()))
            .unwrap();

        assert!(selection.supports_images(custom_model));
    }

    #[test]
    fn auto_subagent_override_preserves_parent_router() {
        let selection = ModelSelection::parse(None).unwrap();
        assert_eq!(
            selection
                .with_subagent_override(Some(AUTO_MODEL.to_string()))
                .display_name(),
            AUTO_MODEL
        );
    }

    #[test]
    fn auxiliary_model_returns_flash() {
        assert_eq!(auxiliary_model(), FLASH_MODEL);
    }

    #[test]
    fn preset_models_are_stable() {
        assert_eq!(preset_models(), &[AUTO_MODEL, FLASH_MODEL, PRO_MODEL]);
        assert!(!preset_models().contains(&LEGACY_FLASH_MODEL));
        assert!(!preset_models().contains(&LEGACY_VISION_MODEL));
    }

    #[test]
    fn alias_model_definitions_are_canonicalized_and_conflicts_fail_closed() {
        let mut models = BTreeMap::new();
        models.insert(
            LEGACY_VISION_MODEL.to_string(),
            ModelDefinition {
                supports_images: Some(false),
                ..ModelDefinition::default()
            },
        );
        let selection =
            ModelSelection::parse_with_models(Some(LEGACY_FLASH_MODEL.to_string()), models)
                .unwrap();
        assert_eq!(selection.display_name(), FLASH_MODEL);
        assert!(!selection.supports_images(FLASH_MODEL));

        let mut conflicting = BTreeMap::new();
        conflicting.insert(
            LEGACY_FLASH_MODEL.to_string(),
            ModelDefinition {
                supports_images: Some(false),
                ..ModelDefinition::default()
            },
        );
        conflicting.insert(
            FLASH_MODEL.to_string(),
            ModelDefinition {
                supports_images: Some(true),
                ..ModelDefinition::default()
            },
        );
        assert!(
            ModelSelection::parse_with_models(None, conflicting)
                .unwrap_err()
                .contains("conflicting model definitions")
        );
    }

    #[test]
    fn explicit_custom_model_is_not_rerouted() {
        let custom_model = "deepseek-v4.1-flash-expires-on-0910";
        let selection = ModelSelection::parse(Some(custom_model.to_string())).unwrap();
        let decision = selection.route(context());
        assert_eq!(decision.actual_model, custom_model);
        assert_eq!(decision.reason, ModelRouteReason::Explicit);
    }

    #[test]
    fn model_validation_accepts_provider_ids_and_rejects_malformed_values() {
        assert!(validate_model("deepseek-reasoner").is_ok());
        assert!(validate_model("vendor/private-model:2026-09").is_ok());
        assert!(validate_model("").is_err());
        assert!(validate_model(" model").is_err());
        assert!(validate_model("model ").is_err());
        assert!(validate_model("model\nname").is_err());
    }

    #[test]
    fn deepseek_models_use_one_million_token_context_window() {
        assert_eq!(max_context_tokens(Some(FLASH_MODEL)), 1_000_000);
        assert_eq!(max_context_tokens(Some(LEGACY_FLASH_MODEL)), 1_000_000);
        assert_eq!(max_context_tokens(Some(LEGACY_VISION_MODEL)), 1_000_000);
        assert_eq!(max_context_tokens(Some(PRO_MODEL)), 1_000_000);
        assert_eq!(max_context_tokens(Some(AUTO_MODEL)), 1_000_000);
        assert_eq!(max_context_tokens(Some("vendor/private-model")), 1_000_000);
        assert_eq!(max_context_tokens(None), 1_000_000);
    }

    #[test]
    fn unset_and_auto_selections_route_to_flash_by_default() {
        for value in [None, Some(AUTO_MODEL.to_string())] {
            let selection = ModelSelection::parse(value).unwrap();
            let decision = selection.route(ModelRouteContext {
                subagent_type: &SubagentType::default(),
                subagent_model: None,
                has_images: false,
            });
            assert_eq!(decision.actual_model, FLASH_MODEL);
            assert_eq!(decision.reason, ModelRouteReason::DefaultFlash);
        }
    }

    #[test]
    fn only_deepseek_flash_accepts_tool_images() {
        assert!(accepts_tool_images(FLASH_MODEL));
        assert!(accepts_tool_images(LEGACY_FLASH_MODEL));
        assert!(!accepts_tool_images(PRO_MODEL));
        assert!(!accepts_tool_images("provider/multimodal-model"));
    }

    #[test]
    fn usd_per_million_accepts_only_finite_non_negative_prices() {
        assert_eq!(UsdPerMillion::new(0.0).map(UsdPerMillion::get), Some(0.0));
        assert_eq!(UsdPerMillion::new(1.5).map(UsdPerMillion::get), Some(1.5));
        for bad in [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(UsdPerMillion::new(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn usd_per_million_rejects_huge_finite_prices() {
        assert_eq!(UsdPerMillion::new(10_000.0).unwrap().get(), 10_000.0);
        for value in [10_000.01, 1e308] {
            assert!(UsdPerMillion::new(value).is_none(), "{value}");
            assert!(serde_json::from_str::<UsdPerMillion>(&value.to_string()).is_err());
        }
    }

    #[test]
    fn price_overrides_are_keyed_by_canonical_model_name() {
        let price = |value| UsdPerMillion::new(value).unwrap();
        let pricing = ModelPriceOverride {
            input_cache_miss: price(1.0),
            input_cache_hit: price(0.1),
            output: price(2.0),
        };
        let models = BTreeMap::from([(
            LEGACY_FLASH_MODEL.to_string(),
            ModelDefinition {
                pricing: Some(pricing),
                ..ModelDefinition::default()
            },
        )]);
        let selection = ModelSelection::parse_with_models(None, models).unwrap();
        assert_eq!(selection.price_overrides().get(FLASH_MODEL), Some(&pricing));
        assert_eq!(selection.price_overrides().len(), 1);
    }

    #[test]
    fn model_runtime_takes_the_model_table_then_the_global_setting() {
        let selection = ModelSelection::parse_with_models(
            Some("small-model".to_string()),
            BTreeMap::from([
                (
                    "small-model".to_string(),
                    ModelDefinition {
                        context_window: Some(128_000),
                        max_output_tokens: Some(32_000),
                        ..ModelDefinition::default()
                    },
                ),
                (
                    LEGACY_FLASH_MODEL.to_string(),
                    ModelDefinition {
                        context_window: Some(500_000),
                        ..ModelDefinition::default()
                    },
                ),
            ]),
        )
        .unwrap();
        let global = ModelRuntimeConfig {
            context_window: Some(200_000),
            auto_compact_token_limit: Some(90_000),
            soft_compact_token_limit: Some(80_000),
            max_output_tokens: Some(20_000),
        };

        let small = selection.runtime_for("small-model", &global);
        assert_eq!(small.context_window, Some(128_000));
        assert_eq!(small.max_output_tokens, Some(32_000));
        assert_eq!(small.auto_compact_token_limit, Some(90_000));
        assert_eq!(small.soft_compact_token_limit, Some(80_000));

        // A model without its own values keeps the global ones.
        assert_eq!(selection.runtime_for("vendor/other", &global), global);
        assert_eq!(
            selection.runtime_for("vendor/other", &ModelRuntimeConfig::default()),
            ModelRuntimeConfig::default()
        );

        // A field the model leaves out falls back to the global one, and an
        // alias reaches the canonical model's table.
        for flash in [FLASH_MODEL, LEGACY_FLASH_MODEL] {
            let flash = selection.runtime_for(flash, &global);
            assert_eq!(flash.context_window, Some(500_000));
            assert_eq!(flash.max_output_tokens, Some(20_000));
        }
    }

    #[test]
    fn routed_model_is_the_selected_model_or_flash_for_auto() {
        for value in [None, Some(AUTO_MODEL.to_string())] {
            assert_eq!(
                ModelSelection::parse(value).unwrap().routed_model(),
                FLASH_MODEL
            );
        }
        assert_eq!(
            ModelSelection::parse(Some(LEGACY_FLASH_MODEL.to_string()))
                .unwrap()
                .routed_model(),
            FLASH_MODEL
        );
        assert_eq!(
            ModelSelection::parse(Some("vendor/private-model".to_string()))
                .unwrap()
                .routed_model(),
            "vendor/private-model"
        );
    }
}
