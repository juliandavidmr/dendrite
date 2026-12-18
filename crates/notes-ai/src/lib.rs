use std::collections::HashMap;

pub use notes_domain::{DesktopCli, ProviderConfig, TaskCategory};

pub trait AiProvider {
    fn complete(&self, model: &str, prompt: &str) -> Result<String, String>;
}

pub struct MockProvider(pub String);

impl AiProvider for MockProvider {
    fn complete(&self, _: &str, _: &str) -> Result<String, String> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AiRoute {
    pub provider: ProviderConfig,
    pub model: String,
}

#[derive(Default)]
pub struct AiRouter(HashMap<TaskCategory, AiRoute>);

impl AiRouter {
    pub fn set(&mut self, category: TaskCategory, route: AiRoute) {
        self.0.insert(category, route);
    }

    pub fn route(&self, category: TaskCategory) -> Option<&AiRoute> {
        self.0.get(&category)
    }
}
