use serde::Deserialize;

#[derive(Deserialize, utoipa::IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(crate) struct PageQuery {
    /// Include superseded completions and terminal requests (history). Default: active records only.
    #[param(default = false)]
    pub(crate) include_inactive: Option<bool>,
    #[param(minimum = 0, default = 0)]
    pub(crate) after: Option<i64>,
    #[param(minimum = 1, maximum = 100, default = 50)]
    pub(crate) limit: Option<i64>,
}
