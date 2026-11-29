//! Crew-compatible API-equivalent estimates. Snapshot of Crew pricing rules, 2026-11-28.
//! These are comparative estimates, not subscription charges or live vendor prices.
#[derive(Debug, Clone, Copy)]
struct ModelRatesPerM {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ModelPricing {
    Priced,
    LocalFree,
    Unpriced,
}

/// Classify a model name into priced cloud, local $0 sovereign, or unpriced unknown.
pub fn classify_model(raw_model: &str) -> ModelPricing {
    match lookup_model_rates(raw_model) {
        None => ModelPricing::Unpriced,
        Some(r)
            if r.input == 0.0 && r.output == 0.0 && r.cache_read == 0.0 && r.cache_write == 0.0 =>
        {
            ModelPricing::LocalFree
        }
        Some(_) => ModelPricing::Priced,
    }
}

/// Calibrated multi-family USD rates per 1M tokens (Anthropic Claude, Google Gemini/Antigravity,
/// OpenAI/Codex, xAI Grok, and `$0.00` local Ollama/MLX models).
pub fn model_rates_per_m(raw_model: &str) -> Option<(f64, f64, f64, f64)> {
    let r = lookup_model_rates(raw_model)?;
    Some((r.input, r.output, r.cache_read, r.cache_write))
}

fn lookup_model_rates(raw_model: &str) -> Option<ModelRatesPerM> {
    let m = raw_model.trim().to_ascii_lowercase();
    if m.is_empty() || m == "<synthetic>" || m == "unknown" {
        return None;
    }
    // Local / self-hosted sovereign models run at $0 API burn.
    // Bare open-weight family names only match when un-namespaced (no `/`) so cloud-hosted
    // vendor slugs like `mistralai/mistral-large` or `meta-llama/llama-3.3-70b` stay unpriced.
    if m.starts_with("ollama/")
        || m.starts_with("mlx/")
        || m.starts_with("local/")
        || (!m.contains('/')
            && (m.contains("llama")
                || m.contains("qwen")
                || m.contains("mistral")
                || m.contains("gemma")
                || m.contains("phi-")))
    {
        return Some(ModelRatesPerM {
            input: 0.0,
            output: 0.0,
            cache_read: 0.0,
            cache_write: 0.0,
        });
    }
    // Anthropic Claude family
    if m.contains("opus-5-5") || m.contains("opus-5.5") {
        return Some(ModelRatesPerM {
            input: 4.0,
            output: 20.0,
            cache_read: 0.2,
            cache_write: 5.0,
        });
    }
    if m.contains("opus") {
        return Some(ModelRatesPerM {
            input: 5.0,
            output: 25.0,
            cache_read: 0.5,
            cache_write: 6.25,
        });
    }
    if m.contains("sonnet-5-5") || m.contains("sonnet-5.5") {
        return Some(ModelRatesPerM {
            input: 2.0,
            output: 10.0,
            cache_read: 0.1,
            cache_write: 2.5,
        });
    }
    if m.contains("sonnet-5") {
        return Some(ModelRatesPerM {
            input: 2.0,
            output: 10.0,
            cache_read: 0.2,
            cache_write: 2.5,
        });
    }
    if m.contains("sonnet") {
        return Some(ModelRatesPerM {
            input: 3.0,
            output: 15.0,
            cache_read: 0.3,
            cache_write: 3.75,
        });
    }
    if m.contains("haiku-5") {
        return Some(ModelRatesPerM {
            input: 0.1,
            output: 0.5,
            cache_read: 0.01,
            cache_write: 0.125,
        });
    }
    if m.contains("haiku") {
        return Some(ModelRatesPerM {
            input: 1.0,
            output: 5.0,
            cache_read: 0.1,
            cache_write: 1.25,
        });
    }
    // Google Gemini / Antigravity family
    if m.contains("gemini") {
        if m.contains("flash") || m.contains("lite") {
            return Some(ModelRatesPerM {
                input: 0.3,
                output: 2.5,
                cache_read: 0.03,
                cache_write: 0.0,
            });
        }
        return Some(ModelRatesPerM {
            input: 2.5,
            output: 15.0,
            cache_read: 0.25,
            cache_write: 0.0,
        });
    }
    // OpenAI / Codex family
    if m.contains("gpt-")
        || m.contains("codex")
        || m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
    {
        if m.contains("mini") || m.contains("nano") {
            return Some(ModelRatesPerM {
                input: 1.1,
                output: 4.4,
                cache_read: 0.11,
                cache_write: 0.0,
            });
        }
        return Some(ModelRatesPerM {
            input: 2.5,
            output: 15.0,
            cache_read: 0.25,
            cache_write: 0.0,
        });
    }
    // xAI Grok family
    if m.contains("grok") {
        return Some(ModelRatesPerM {
            input: 3.0,
            output: 15.0,
            cache_read: 0.75,
            cache_write: 0.0,
        });
    }
    // DeepSeek / generic frontier fallback
    if m.contains("deepseek") {
        return Some(ModelRatesPerM {
            input: 0.55,
            output: 2.19,
            cache_read: 0.14,
            cache_write: 0.0,
        });
    }
    None
}

/// Computes `(actual_cost_usd, cache_savings_usd)` for a token turn.
pub fn compute_cost_and_cache_savings(
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
) -> (f64, f64) {
    let Some(rates) = lookup_model_rates(model) else {
        return (0.0, 0.0);
    };
    let cost = (input_tokens as f64 * rates.input
        + output_tokens as f64 * rates.output
        + cache_read_tokens as f64 * rates.cache_read
        + cache_write_tokens as f64 * rates.cache_write)
        / 1_000_000.0;
    let delta = (rates.input - rates.cache_read).max(0.0);
    let saved = (cache_read_tokens as f64 * delta) / 1_000_000.0;
    (
        if cost.is_finite() && cost >= 0.0 {
            cost
        } else {
            0.0
        },
        if saved.is_finite() && saved >= 0.0 {
            saved
        } else {
            0.0
        },
    )
}
