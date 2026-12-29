//! ```compile_fail
//! use fleet_store::FileStore;
//! ```
//! ```compile_fail
//! use fleet_runtime::FakeRuntime;
//! ```
//! ```compile_fail
//! use fleet_forge::FakeForge;
//! ```
//! ```compile_fail
//! use fleet_manager::Manager;
//! ```
//! ```compile_fail
//! use fleet_exec::run;
//! ```
//! ```compile_fail
//! use fleet_plugin::StdioPlugins;
//! ```
//! ```compile_fail
//! use fleet_gateway::FakeGateway;
//! ```
//! ```compile_fail
//! use otel_env::Telemetry;
//! ```
//! ```compile_fail
//! use fleet_broker::Client;
//! ```

pub mod change_request;
pub mod conversation;
pub mod cron_task;
pub mod forge;
pub mod gateway;
pub mod grant;
pub mod listener;
pub mod login;
pub mod plugin;
pub mod task;
pub mod workflow;

pub use change_request::{ChangeRequestController, ChangeRequestInput, ChangeRequestObservations};
pub use conversation::{ConversationController, ConversationInput, ConversationObservations};
pub use cron_task::{CronTaskController, CronTaskInput};
pub use forge::{ForgeController, ForgeInput, ForgeObservations};
pub use gateway::{GatewayController, GatewayInput, GatewayObservations};
pub use grant::{GrantController, GrantInput, stopped_waiting};
pub use listener::{ListenerController, ListenerInput, ListenerObservations};
pub use login::{Ask, Destination, LoginController, LoginInput, LoginObservations};
pub use task::{
    MAX_ATTEMPTS, RELEASE_GRACE_MS, RETRY_BACKOFF_MAX_MS, RETRY_DELAY_MS, SESSION_RECHECK_MS,
    TaskController, TaskInput,
};
pub use workflow::{WorkflowController, WorkflowInput};
