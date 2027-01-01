//! Non-interactive command implementations, one function per `raptorctl`
//! subcommand. Each prints a table by default or the raw server JSON with
//! `--json`.

use crate::api;
use crate::api::ListArgs;
use crate::client::Client;
use crate::config::Config;
use crate::print::{opt, table};
use anyhow::Result;
use clap::Subcommand;
use raptor_api_types::{
    DsAssignment, DsCreate, DsInvalidate, DynamicRolloutGroupTemplate, ModuleRef, RolloutCondition,
    RolloutCreate, SmCreate, SmTypeKeyRest, TagCreate, TargetCreate, TargetUpdate, UserCreate,
    UserUpdate,
};

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

// ---------------------------------------------------------------------
// login
// ---------------------------------------------------------------------

pub async fn login(url: Option<String>, user: Option<String>) -> Result<()> {
    let mut cfg = Config::load().unwrap_or_default();
    let url = url
        .or_else(|| cfg.url.clone())
        .ok_or_else(|| anyhow::anyhow!("--url required on first login"))?;
    let user = user
        .or_else(|| cfg.user.clone())
        .ok_or_else(|| anyhow::anyhow!("--user required on first login"))?;
    let pass = rpassword::prompt_password(format!("password for {user}: "))?;

    cfg.url = Some(url);
    cfg.user = Some(user);
    cfg.pass = Some(pass);
    let resolved = cfg.clone().resolve(None, None)?;
    let client = Client::new(&resolved);
    // Any authenticated GET proves the credentials work.
    api::targets::list(&client, &ListArgs::default()).await?;

    cfg.save()?;
    println!("logged in as {}", resolved.user);
    Ok(())
}

// ---------------------------------------------------------------------
// target
// ---------------------------------------------------------------------

#[derive(Subcommand)]
pub enum TargetCmd {
    /// List targets
    List {
        #[arg(short = 'q', long)]
        query: Option<String>,
        #[arg(long)]
        sort: Option<String>,
        #[arg(long)]
        limit: Option<u64>,
        #[arg(long)]
        offset: Option<u64>,
    },
    /// Show one target
    Get { controller_id: String },
    /// Register a new target
    Create {
        controller_id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// Organisational group, `/`-separated for hierarchy (plant-a/line-3)
        #[arg(long)]
        group: Option<String>,
    },
    /// Update a target's mutable fields
    Set {
        controller_id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        request_attributes: bool,
        /// Move the target into a group; omitting it leaves the current one
        #[arg(long)]
        group: Option<String>,
    },
    /// Delete a target
    Delete { controller_id: String },
    /// Show reported device attributes
    Attributes { controller_id: String },
    #[command(subcommand)]
    Tag(TargetTagCmd),
    #[command(subcommand)]
    Type(TargetTypeCmd),
    /// Assign a distribution set to a target
    Assign {
        controller_id: String,
        #[arg(long)]
        ds: i64,
        /// forced (default) | soft | timeforced | downloadonly
        #[arg(long)]
        force: Option<String>,
    },
    /// List a target's actions
    Actions { controller_id: String },
}

#[derive(Subcommand)]
pub enum TargetTagCmd {
    Add { controller_id: String, tag: String },
    Rm { controller_id: String, tag: String },
}

/// A target's type constrains which distribution-set types it will accept, so
/// it is a correctness setting, not just an organisational one.
#[derive(Subcommand)]
pub enum TargetTypeCmd {
    /// List the target types the server knows, with the distribution-set
    /// types each one accepts
    List,
    /// Constrain a target to a target type, by name
    Set {
        controller_id: String,
        target_type: String,
    },
    /// Drop a target's type constraint, letting it accept any set type
    Clear { controller_id: String },
}

pub async fn target(c: &Client, cmd: TargetCmd, json: bool) -> Result<()> {
    match cmd {
        TargetCmd::List {
            query,
            sort,
            limit,
            offset,
        } => {
            let args = ListArgs {
                q: query,
                sort,
                limit,
                offset,
            };
            let page = api::targets::list(c, &args).await?;
            if json {
                return print_json(&page);
            }
            let rows = page
                .content
                .iter()
                .map(|t| {
                    vec![
                        t.controller_id.clone(),
                        t.name.clone(),
                        match &t.version_mismatch {
                            Some(m) => format!("{} ≠ reports {}", t.update_status, m.reported),
                            None => t.update_status.clone(),
                        },
                        t.assigned_ds
                            .as_ref()
                            .map(|d| format!("{}:{}", d.name, d.version))
                            .unwrap_or_else(|| "-".into()),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["CONTROLLER_ID", "NAME", "STATUS", "ASSIGNED_DS"], &rows);
            println!("{} of {} shown", page.content.len(), page.total);
        }
        TargetCmd::Get { controller_id } => {
            let t = api::targets::get(c, &controller_id).await?;
            if json {
                return print_json(&t);
            }
            println!("controllerId  {}", t.controller_id);
            println!("name          {}", t.name);
            println!("description   {}", opt(&t.description));
            println!("updateStatus  {}", t.update_status);
            // The DTO carries only the type's id; resolve it to a name, since
            // the id is not what any other command takes.
            println!(
                "targetType    {}",
                match t.target_type {
                    None => "-".to_string(),
                    Some(id) => api::types::target_types(c)
                        .await?
                        .into_iter()
                        .find(|tt| tt.id == id)
                        .map(|tt| tt.name)
                        .unwrap_or_else(|| format!("{id} (unknown)")),
                }
            );
            println!(
                "installedDS   {}",
                t.installed_ds
                    .map(|d| format!("{}:{}", d.name, d.version))
                    .unwrap_or_else(|| "-".into())
            );
            println!(
                "assignedDS    {}",
                t.assigned_ds
                    .map(|d| format!("{}:{}", d.name, d.version))
                    .unwrap_or_else(|| "-".into())
            );
            if let Some(m) = &t.version_mismatch {
                println!(
                    "version       ≠ reports {}, installed set is {}",
                    m.reported, m.expected
                );
            }
            println!(
                "tags          {}",
                if t.tags.is_empty() {
                    "-".into()
                } else {
                    t.tags
                        .iter()
                        .map(|tag| tag.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            );
        }
        TargetCmd::Create {
            controller_id,
            name,
            description,
            group,
        } => {
            let body = TargetCreate {
                controller_id,
                name,
                description,
                security_token: None,
                target_type: None,
                group,
            };
            let t = api::targets::create(c, &body).await?;
            if json {
                return print_json(&t);
            }
            println!("created {}", t.controller_id);
        }
        TargetCmd::Set {
            controller_id,
            name,
            description,
            request_attributes,
            group,
        } => {
            let body = TargetUpdate {
                name,
                description,
                security_token: None,
                request_attributes: request_attributes.then_some(true),
                group,
            };
            let t = api::targets::update(c, &controller_id, &body).await?;
            if json {
                return print_json(&t);
            }
            println!("updated {}", t.controller_id);
        }
        TargetCmd::Delete { controller_id } => {
            api::targets::delete(c, &controller_id).await?;
            println!("deleted {controller_id}");
        }
        TargetCmd::Attributes { controller_id } => {
            let attrs = api::targets::attributes(c, &controller_id).await?;
            if json {
                return print_json(&attrs);
            }
            let rows = attrs
                .iter()
                .map(|(k, v)| vec![k.clone(), v.clone()])
                .collect::<Vec<_>>();
            table(&["KEY", "VALUE"], &rows);
        }
        TargetCmd::Tag(tag_cmd) => match tag_cmd {
            TargetTagCmd::Add { controller_id, tag } => {
                let id = api::tags::find_id(c, api::tags::Kind::Target, &tag).await?;
                api::tags::assign(c, api::tags::Kind::Target, id, &controller_id).await?;
                println!("tagged {controller_id} with {tag}");
            }
            TargetTagCmd::Rm { controller_id, tag } => {
                let id = api::tags::find_id(c, api::tags::Kind::Target, &tag).await?;
                api::tags::unassign(c, api::tags::Kind::Target, id, &controller_id).await?;
                println!("untagged {controller_id} from {tag}");
            }
        },
        TargetCmd::Type(type_cmd) => match type_cmd {
            TargetTypeCmd::List => {
                let types = api::types::target_types(c).await?;
                if json {
                    return print_json(&types);
                }
                let mut rows = Vec::with_capacity(types.len());
                for t in &types {
                    let compatible = api::types::target_type_compatible(c, t.id)
                        .await?
                        .iter()
                        .map(|d| d.key.clone())
                        .collect::<Vec<_>>();
                    rows.push(vec![
                        t.id.to_string(),
                        t.name.clone(),
                        opt(&t.description),
                        if compatible.is_empty() {
                            "-".into()
                        } else {
                            compatible.join(", ")
                        },
                    ]);
                }
                table(&["ID", "NAME", "DESCRIPTION", "ACCEPTS_DS_TYPES"], &rows);
            }
            TargetTypeCmd::Set {
                controller_id,
                target_type,
            } => {
                let tt = api::types::find_target_type(c, &target_type).await?;
                api::types::assign_target_type(c, &controller_id, tt.id).await?;
                println!("{controller_id} is now target type {} ({})", tt.name, tt.id);
            }
            TargetTypeCmd::Clear { controller_id } => {
                api::types::unassign_target_type(c, &controller_id).await?;
                println!("{controller_id} is now untyped");
            }
        },
        TargetCmd::Assign {
            controller_id,
            ds,
            force,
        } => {
            let body = DsAssignment {
                id: ds,
                assign_type: force,
                forcetime: None,
                maintenance_window: None,
                external_ref: None,
            };
            let r = api::actions::assign(c, &controller_id, &body).await?;
            if json {
                return print_json(&r);
            }
            println!(
                "assigned {} (already assigned {})",
                r.assigned, r.already_assigned
            );
        }
        TargetCmd::Actions { controller_id } => {
            let page =
                api::actions::list_for_target(c, &controller_id, &ListArgs::default()).await?;
            if json {
                return print_json(&page);
            }
            let rows = page
                .content
                .iter()
                .map(|a| {
                    vec![
                        a.id.to_string(),
                        a.action_type.clone(),
                        a.status.clone(),
                        a.detail_status.clone(),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["ID", "TYPE", "STATUS", "DETAIL"], &rows);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// tag
// ---------------------------------------------------------------------

/// Tag lifecycle, separate from `target tag add|rm` which only *assigns* an
/// existing tag.
#[derive(Subcommand)]
pub enum TagCmd {
    /// List tags
    List {
        /// Operate on distribution-set tags instead of target tags
        #[arg(long)]
        ds: bool,
    },
    /// Create a tag
    Create {
        name: String,
        #[arg(long)]
        description: Option<String>,
        /// Display colour, e.g. `#4caf50` (hawkBit's British spelling)
        #[arg(long)]
        colour: Option<String>,
        #[arg(long)]
        ds: bool,
    },
    /// Delete a tag by name, unassigning it from everything that carries it
    Delete {
        name: String,
        #[arg(long)]
        ds: bool,
    },
}

pub async fn tag(c: &Client, cmd: TagCmd, json: bool) -> Result<()> {
    use api::tags::Kind;
    match cmd {
        TagCmd::List { ds } => {
            let kind = if ds { Kind::Ds } else { Kind::Target };
            let tags = api::tags::list(c, kind).await?;
            if json {
                return print_json(&tags);
            }
            let rows = tags
                .iter()
                .map(|t| {
                    vec![
                        t.id.to_string(),
                        t.name.clone(),
                        opt(&t.description),
                        t.assigned_count.to_string(),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["ID", "NAME", "DESCRIPTION", "ASSIGNED"], &rows);
        }
        TagCmd::Create {
            name,
            description,
            colour,
            ds,
        } => {
            let kind = if ds { Kind::Ds } else { Kind::Target };
            let t = api::tags::create(
                c,
                kind,
                &TagCreate {
                    name,
                    description,
                    colour,
                },
            )
            .await?;
            if json {
                return print_json(&t);
            }
            println!("created {} tag {} ({})", kind.label(), t.id, t.name);
        }
        TagCmd::Delete { name, ds } => {
            let kind = if ds { Kind::Ds } else { Kind::Target };
            let id = api::tags::find_id(c, kind, &name).await?;
            api::tags::delete(c, kind, id).await?;
            println!("deleted {} tag {name}", kind.label());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// user
// ---------------------------------------------------------------------

/// Operator accounts (admin only). Passwords are read from a TTY prompt, or
/// one line of stdin when piped, never from the command line.
#[derive(Subcommand)]
pub enum UserCmd {
    List,
    /// Create a local user; prompts for the password
    Create {
        username: String,
        #[arg(long, value_enum)]
        role: RoleArg,
    },
    /// Change a user's role, enabled state or password
    Set {
        username: String,
        #[arg(long, value_enum)]
        role: Option<RoleArg>,
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        #[arg(long)]
        disable: bool,
        /// Prompt for a new password
        #[arg(long)]
        password: bool,
    },
    /// Delete a user and end their sessions
    Delete {
        username: String,
        /// Skip the confirmation prompt.
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum RoleArg {
    Admin,
    #[value(alias = "read_only")]
    ReadOnly,
}

impl RoleArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::ReadOnly => "read_only",
        }
    }
}

fn read_password(username: &str) -> Result<String> {
    use std::io::IsTerminal;
    let pw = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(format!("new password for {username}: "))?
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        line.trim_end_matches(['\r', '\n']).to_string()
    };
    anyhow::ensure!(!pw.is_empty(), "password must not be empty");
    Ok(pw)
}

pub async fn user(c: &Client, cmd: UserCmd, json: bool) -> Result<()> {
    match cmd {
        UserCmd::List => {
            let users = api::users::list(c).await?;
            if json {
                return print_json(&users);
            }
            let rows = users
                .iter()
                .map(|u| {
                    vec![
                        u.id.to_string(),
                        u.username.clone(),
                        u.role.clone(),
                        u.source.clone(),
                        if u.enabled { "yes" } else { "no" }.into(),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["ID", "USERNAME", "ROLE", "SOURCE", "ENABLED"], &rows);
        }
        UserCmd::Create { username, role } => {
            let password = read_password(&username)?;
            let u = api::users::create(
                c,
                &UserCreate {
                    username,
                    password,
                    role: role.as_str().into(),
                    enabled: None,
                },
            )
            .await?;
            if json {
                return print_json(&u);
            }
            println!("created user {} ({})", u.username, u.role);
        }
        UserCmd::Set {
            username,
            role,
            enable,
            disable,
            password,
        } => {
            let body = UserUpdate {
                role: role.map(|r| r.as_str().into()),
                enabled: (enable || disable).then_some(enable),
                password: if password {
                    Some(read_password(&username)?)
                } else {
                    None
                },
            };
            anyhow::ensure!(
                body != UserUpdate::default(),
                "nothing to change: pass --role, --enable, --disable or --password"
            );
            let id = api::users::find_id(c, &username).await?;
            let u = api::users::update(c, id, &body).await?;
            if json {
                return print_json(&u);
            }
            println!("updated user {}", u.username);
        }
        UserCmd::Delete { username, yes } => {
            let id = api::users::find_id(c, &username).await?;
            if !yes && !confirm(&format!("delete user {username}?"))? {
                return Ok(());
            }
            api::users::delete(c, id).await?;
            println!("deleted user {username}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// module
// ---------------------------------------------------------------------

#[derive(Subcommand)]
pub enum ModuleCmd {
    List {
        #[arg(short = 'q', long)]
        query: Option<String>,
    },
    /// Show a module, its artifacts and, for a signed MCUboot image, the
    /// signing-key hash and image version
    Get { module_id: i64 },
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: String,
        /// os | application | firmware
        #[arg(long = "type")]
        module_type: String,
        #[arg(long)]
        vendor: Option<String>,
    },
    /// Delete a module and its artifacts. Refused while a distribution set
    /// references it
    Delete { module_id: i64 },
    #[command(subcommand)]
    Type(ModuleTypeCmd),
}

#[derive(Subcommand)]
pub enum ModuleTypeCmd {
    /// Signing keys: artifacts on modules of a type with keys must be MCUboot
    /// images signed by one of them. No keys means no check
    #[command(subcommand)]
    Key(TypeKeyCmd),
}

#[derive(Subcommand)]
pub enum TypeKeyCmd {
    /// Register a public key (`imgtool getpub --encoding pem`) on a module type
    Add {
        module_type: String,
        pem_file: std::path::PathBuf,
    },
    /// List a module type's signing keys
    List { module_type: String },
    /// Remove a signing key, by id or a unique prefix of its key hash
    Rm { module_type: String, key: String },
}

/// The one key in `keys` that `wanted` names, as an id or a key-hash prefix.
fn pick_key<'a>(keys: &'a [SmTypeKeyRest], wanted: &str) -> Result<&'a SmTypeKeyRest> {
    let by_hash: Vec<_> = keys
        .iter()
        .filter(|k| k.key_hash.starts_with(&wanted.to_ascii_lowercase()))
        .collect();
    let by_id = wanted
        .parse::<i64>()
        .ok()
        .and_then(|id| keys.iter().find(|k| k.id == id));
    match (by_id, by_hash.as_slice()) {
        (Some(k), _) => Ok(k),
        (None, [k]) => Ok(k),
        (None, []) => anyhow::bail!("no key with id or key-hash prefix '{wanted}'"),
        (None, _) => anyhow::bail!("key-hash prefix '{wanted}' matches {} keys", by_hash.len()),
    }
}

async fn module_type_key(c: &Client, cmd: TypeKeyCmd, json: bool) -> Result<()> {
    match cmd {
        TypeKeyCmd::Add {
            module_type,
            pem_file,
        } => {
            let pem = std::fs::read_to_string(&pem_file)
                .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", pem_file.display()))?;
            let t = api::types::find_sm_type(c, &module_type).await?;
            let k = api::types::sm_type_key_add(c, t.id, pem).await?;
            if json {
                return print_json(&k);
            }
            println!(
                "added {} key {} to module type {module_type} (key {})",
                k.algorithm, k.key_hash, k.id
            );
        }
        TypeKeyCmd::List { module_type } => {
            let t = api::types::find_sm_type(c, &module_type).await?;
            let keys = api::types::sm_type_keys(c, t.id).await?;
            if json {
                return print_json(&keys);
            }
            let rows = keys
                .iter()
                .map(|k| vec![k.id.to_string(), k.algorithm.clone(), k.key_hash.clone()])
                .collect::<Vec<_>>();
            table(&["ID", "ALGORITHM", "KEY_HASH"], &rows);
        }
        TypeKeyCmd::Rm { module_type, key } => {
            let t = api::types::find_sm_type(c, &module_type).await?;
            let keys = api::types::sm_type_keys(c, t.id).await?;
            let k = pick_key(&keys, &key)?;
            api::types::sm_type_key_rm(c, t.id, k.id).await?;
            println!("removed key {} from module type {module_type}", k.key_hash);
        }
    }
    Ok(())
}

pub async fn module(c: &Client, cmd: ModuleCmd, json: bool) -> Result<()> {
    match cmd {
        ModuleCmd::List { query } => {
            let args = ListArgs {
                q: query,
                ..Default::default()
            };
            let page = api::modules::list(c, &args).await?;
            if json {
                return print_json(&page);
            }
            let rows = page
                .content
                .iter()
                .map(|m| {
                    vec![
                        m.id.to_string(),
                        m.name.clone(),
                        m.version.clone(),
                        m.module_type.clone(),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["ID", "NAME", "VERSION", "TYPE"], &rows);
        }
        ModuleCmd::Get { module_id } => {
            let m = api::modules::get(c, module_id).await?;
            if json {
                return print_json(&m);
            }
            let artifacts = api::modules::artifact_list(c, module_id).await?;
            let mcuboot = api::modules::mcuboot(c, module_id).await?;
            println!("id           {}", m.id);
            println!("name         {}:{}", m.name, m.version);
            println!("type         {}", m.module_type);
            println!("vendor       {}", opt(&m.vendor));
            println!("signing key  {}", opt(&mcuboot.keyhash));
            println!("mcuboot      {}", opt(&mcuboot.version));
            println!(
                "artifacts    {}",
                if artifacts.is_empty() {
                    "-".to_string()
                } else {
                    artifacts
                        .iter()
                        .map(|a| format!("{} ({} B)", a.provided_filename, a.size))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            );
        }
        ModuleCmd::Create {
            name,
            version,
            module_type,
            vendor,
        } => {
            let body = SmCreate {
                name,
                version,
                module_type,
                vendor,
                description: None,
            };
            let m = api::modules::create(c, &body).await?;
            if json {
                return print_json(&m);
            }
            println!("created module {} ({})", m.id, m.name);
        }
        ModuleCmd::Delete { module_id } => {
            api::modules::delete(c, module_id).await?;
            println!("deleted module {module_id}");
        }
        ModuleCmd::Type(ModuleTypeCmd::Key(cmd)) => return module_type_key(c, cmd, json).await,
    }
    Ok(())
}

// ---------------------------------------------------------------------
// artifact
// ---------------------------------------------------------------------

#[derive(Subcommand)]
pub enum ArtifactCmd {
    Upload {
        module_id: i64,
        file: std::path::PathBuf,
    },
    List {
        module_id: i64,
    },
    Delete {
        module_id: i64,
        artifact_id: i64,
    },
}

pub async fn artifact(c: &Client, cmd: ArtifactCmd, json: bool) -> Result<()> {
    match cmd {
        ArtifactCmd::Upload { module_id, file } => {
            eprintln!("uploading {}...", file.display());
            let a = api::modules::artifact_upload(c, module_id, &file).await?;
            if json {
                return print_json(&a);
            }
            println!(
                "uploaded artifact {} ({} bytes, sha256 {} verified)",
                a.id, a.size, a.hashes.sha256
            );
        }
        ArtifactCmd::List { module_id } => {
            let list = api::modules::artifact_list(c, module_id).await?;
            if json {
                return print_json(&list);
            }
            let rows = list
                .iter()
                .map(|a| {
                    vec![
                        a.id.to_string(),
                        a.provided_filename.clone(),
                        a.size.to_string(),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["ID", "FILENAME", "SIZE"], &rows);
        }
        ArtifactCmd::Delete {
            module_id,
            artifact_id,
        } => {
            api::modules::artifact_delete(c, module_id, artifact_id).await?;
            println!("deleted artifact {artifact_id}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// distribution set
// ---------------------------------------------------------------------

#[derive(Subcommand)]
pub enum DsCmd {
    List {
        #[arg(short = 'q', long)]
        query: Option<String>,
    },
    Get {
        id: i64,
    },
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: String,
        #[arg(long = "type")]
        ds_type: String,
        /// May be repeated to bundle several modules.
        #[arg(long = "module")]
        modules: Vec<i64>,
    },
    /// Withdraw a set: it can no longer be assigned or rolled out, and any
    /// auto-assignment referencing it is detached. Cannot be undone.
    Invalidate {
        id: i64,
        /// Also stop rollouts deploying this set.
        #[arg(long)]
        cancel_rollouts: bool,
        /// What happens to in-flight actions on this set.
        #[arg(long, value_enum, default_value_t = CancelActions::None)]
        cancel_actions: CancelActions,
        /// Skip the confirmation prompt.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Delete a set. Refused while any action references it; its modules stay
    /// for `module delete`
    Delete {
        id: i64,
    },
    #[command(subcommand)]
    Tag(DsTagCmd),
}

/// `actionCancelationType` on the invalidate body. hawkBit spells the last one
/// `force` here — *not* `forced`, which is the assignment vocabulary — so the
/// alias exists to keep that mix-up from failing the request.
#[derive(Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum CancelActions {
    /// Leave them running, so a device mid-install still reports its result.
    None,
    /// Ask devices to stop; the action ends when the device confirms.
    Soft,
    /// Cancel server-side at once, without waiting for the device.
    #[value(alias = "forced")]
    Force,
}

impl CancelActions {
    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Soft => "soft",
            Self::Force => "force",
        }
    }
}

/// Ask before something irreversible. A non-TTY stdin (CI, a pipe) answers
/// yes: there is nobody to ask, and failing closed would break scripts that
/// have no way to pass `--yes` to a command they already invoke.
fn confirm(question: &str) -> Result<bool> {
    use std::io::{IsTerminal, Write};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return Ok(true);
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    stdin.read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// Assign/unassign an existing distribution-set tag — `raptorctl tag create
/// --ds` makes the tag itself. Mirrors `target tag`.
#[derive(Subcommand)]
pub enum DsTagCmd {
    Add { id: i64, tag: String },
    Rm { id: i64, tag: String },
}

pub async fn ds(c: &Client, cmd: DsCmd, json: bool) -> Result<()> {
    match cmd {
        DsCmd::List { query } => {
            let args = ListArgs {
                q: query,
                ..Default::default()
            };
            let page = api::distribution_sets::list(c, &args).await?;
            if json {
                return print_json(&page);
            }
            let rows = page
                .content
                .iter()
                .map(|d| {
                    vec![
                        d.id.to_string(),
                        d.name.clone(),
                        d.version.clone(),
                        d.ds_type.clone(),
                        d.complete.to_string(),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["ID", "NAME", "VERSION", "TYPE", "COMPLETE"], &rows);
        }
        DsCmd::Delete { id } => {
            api::distribution_sets::delete(c, id).await?;
            println!("deleted distribution set {id}");
        }
        DsCmd::Get { id } => {
            let d = api::distribution_sets::get(c, id).await?;
            if json {
                return print_json(&d);
            }
            println!("id           {}", d.id);
            println!("name         {}:{}", d.name, d.version);
            println!("type         {}", d.ds_type);
            println!("complete     {}", d.complete);
            println!("valid        {}", d.valid);
            println!(
                "modules      {}",
                d.modules
                    .iter()
                    .map(|m| format!("{}:{}", m.name, m.version))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for m in &d.modules {
                if let Some(k) = api::modules::mcuboot(c, m.id).await?.keyhash {
                    println!("signing key  {}:{}  {k}", m.name, m.version);
                }
            }
        }
        DsCmd::Create {
            name,
            version,
            ds_type,
            modules,
        } => {
            let body = DsCreate {
                name,
                version,
                ds_type,
                description: None,
                required_migration_step: false,
                modules: modules.into_iter().map(|id| ModuleRef { id }).collect(),
            };
            let d = api::distribution_sets::create(c, &body).await?;
            if json {
                return print_json(&d);
            }
            println!(
                "created distribution set {} ({}:{})",
                d.id, d.name, d.version
            );
        }
        DsCmd::Invalidate {
            id,
            cancel_rollouts,
            cancel_actions,
            yes,
        } => {
            // Fetch first: it names the set in the prompt and in the record
            // printed afterwards, and turns a wrong id into a 404 before
            // anything is written.
            let d = api::distribution_sets::get(c, id).await?;
            let question = format!(
                "invalidate distribution set {} ({}:{})? this cannot be undone.",
                d.id, d.name, d.version
            );
            if !yes && !confirm(&question)? {
                println!("aborted");
                return Ok(());
            }
            let body = DsInvalidate {
                action_cancelation_type: Some(cancel_actions.as_str().into()),
                cancel_rollouts,
            };
            api::distribution_sets::invalidate(c, id, &body).await?;
            if json {
                // Re-read rather than echo `d`, whose `valid` is now stale.
                return print_json(&api::distribution_sets::get(c, id).await?);
            }
            println!(
                "invalidated distribution set {} ({}:{})",
                d.id, d.name, d.version
            );
        }
        DsCmd::Tag(tag_cmd) => {
            use api::tags::Kind::Ds;
            match tag_cmd {
                DsTagCmd::Add { id, tag } => {
                    let tag_id = api::tags::find_id(c, Ds, &tag).await?;
                    api::tags::assign(c, Ds, tag_id, &id.to_string()).await?;
                    println!("tagged distribution set {id} with {tag}");
                }
                DsTagCmd::Rm { id, tag } => {
                    let tag_id = api::tags::find_id(c, Ds, &tag).await?;
                    api::tags::unassign(c, Ds, tag_id, &id.to_string()).await?;
                    println!("untagged distribution set {id} from {tag}");
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// publish
// ---------------------------------------------------------------------

/// `module create` -> `artifact upload` -> `ds create`, threaded by id. The
/// three calls are always the same for one image; this exists so a caller
/// doesn't have to carry the module id between them via `--json` + `jq`.
pub struct PublishArgs {
    pub file: std::path::PathBuf,
    pub version: String,
    pub name: Option<String>,
    pub module_type: String,
    pub ds_type: Option<String>,
    pub vendor: Option<String>,
}

/// The server's two type vocabularies as `publish` needs them: the
/// software-module type keys, and every distribution-set type key with the
/// module-type keys it makes mandatory.
///
/// They are *not* interchangeable — a module is `os`/`application`/`firmware`,
/// the set wrapping it is `os`/`app`/`os_app` — which is why both are checked
/// here rather than discovered one HTTP error at a time.
#[derive(Debug, Default)]
pub struct TypeCatalogue {
    pub module_types: Vec<String>,
    /// `(ds type key, its mandatory module-type keys)`
    pub ds_types: Vec<(String, Vec<String>)>,
}

async fn fetch_type_catalogue(c: &Client) -> Result<TypeCatalogue> {
    let module_types = api::types::sm_types(c)
        .await?
        .into_iter()
        .map(|t| t.key)
        .collect();
    let mut ds_types = Vec::new();
    for t in api::types::ds_types(c).await? {
        let mandatory = api::types::ds_type_mandatory(c, t.id)
            .await?
            .into_iter()
            .map(|m| m.key)
            .collect();
        ds_types.push((t.key, mandatory));
    }
    Ok(TypeCatalogue {
        module_types,
        ds_types,
    })
}

fn join_keys(keys: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let joined = keys
        .into_iter()
        .map(|k| k.as_ref().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.is_empty() {
        "(none configured)".into()
    } else {
        joined
    }
}

/// Validate the module type and settle on a distribution-set type, before any
/// write happens.
///
/// With no `--ds-type` the set type is derived: an exactly-matching key wins
/// (`os` module → `os` set, which is also what `os_app` would match on
/// mandatory composition alone), otherwise the single set type that requires
/// exactly this module type (`application` → `app`). Anything ambiguous is an
/// error asking for `--ds-type` rather than a guess, because guessing wrong
/// produces an incomplete set that only fails much later, at assign time.
fn resolve_publish_types(
    cat: &TypeCatalogue,
    module_type: &str,
    ds_type: Option<&str>,
) -> Result<String> {
    let ds_keys = || join_keys(cat.ds_types.iter().map(|(k, _)| k));

    if !cat.module_types.iter().any(|k| k == module_type) {
        anyhow::bail!(
            "unknown software-module type '{module_type}' — the server accepts: {}.\n\
             (Distribution-set types are a separate vocabulary: {}. Pass one with --ds-type.)",
            join_keys(&cat.module_types),
            ds_keys(),
        );
    }

    if let Some(d) = ds_type {
        if !cat.ds_types.iter().any(|(k, _)| k == d) {
            anyhow::bail!(
                "unknown distribution-set type '{d}' — the server accepts: {}.\n\
                 (Software-module types are a separate vocabulary: {}. Pass one with --module-type.)",
                ds_keys(),
                join_keys(&cat.module_types),
            );
        }
        return Ok(d.to_string());
    }

    if let Some((k, _)) = cat.ds_types.iter().find(|(k, _)| k == module_type) {
        return Ok(k.clone());
    }
    let mut fits = cat
        .ds_types
        .iter()
        .filter(|(_, m)| m.len() == 1 && m[0] == module_type);
    match (fits.next(), fits.next()) {
        (Some((k, _)), None) => Ok(k.clone()),
        _ => anyhow::bail!(
            "cannot derive a distribution-set type for module type '{module_type}' — \
             pass one with --ds-type. The server accepts: {}.",
            ds_keys(),
        ),
    }
}

/// Defaults to the filename with a trailing `-<version>.swu` stripped —
/// how release artifacts are usually named. Falls back to the filename
/// without its extension if that suffix isn't present.
fn default_publish_name(file: &std::path::Path, version: &str) -> String {
    let filename = file.file_name().unwrap_or_default().to_string_lossy();
    filename
        .strip_suffix(&format!("-{version}.swu"))
        .map(str::to_string)
        .unwrap_or_else(|| {
            file.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| filename.to_string())
        })
}

/// Refuses a path that is not a readable regular file, before `publish` writes
/// anything to the server.
fn check_publish_file(path: &std::path::Path) -> Result<()> {
    let meta = std::fs::metadata(path)
        .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
    if !meta.is_file() {
        anyhow::bail!("not a file: {}", path.display());
    }
    std::fs::File::open(path)
        .map_err(|e| anyhow::anyhow!("cannot open {}: {e}", path.display()))?;
    Ok(())
}

/// Runs the server's signature check when the module type has signing keys,
/// so a file the upload would refuse creates no module. The server still
/// checks the upload itself, so an unreadable key list only warns.
async fn check_publish_signature(
    c: &Client,
    module_type: &str,
    file: &std::path::Path,
) -> Result<()> {
    let keys = async {
        let t = api::types::find_sm_type(c, module_type).await?;
        let keys = api::types::sm_type_keys(c, t.id).await?;
        anyhow::Ok((t.id, keys.len()))
    };
    match keys.await {
        Ok((_, 0)) => Ok(()),
        Ok((type_id, _)) => {
            let check = api::types::sm_type_key_verify(c, type_id, file)
                .await
                .map_err(|e| e.context(format!("{} was not published", file.display())))?;
            if let Some(k) = check.key_hash {
                eprintln!("signed by registered key {k}");
            }
            Ok(())
        }
        Err(e) => {
            eprintln!(
                "warning: could not read module type {module_type}'s signing keys ({e:#}); the server checks the upload"
            );
            Ok(())
        }
    }
}

/// Deletes the module a failed `publish` created, so it does not strand an
/// empty or unreleased module, and returns the error that stopped it.
async fn discard_module(c: &Client, module_id: i64, err: anyhow::Error) -> anyhow::Error {
    match api::modules::delete(c, module_id).await {
        Ok(()) => {
            eprintln!("deleted module {module_id}, which this publish created");
            err
        }
        Err(del) => err.context(format!(
            "module {module_id} was left behind ({del:#}); remove it with `raptorctl module delete {module_id}`"
        )),
    }
}

pub async fn publish(c: &Client, args: PublishArgs, json: bool) -> Result<()> {
    check_publish_file(&args.file)?;
    let name = args
        .name
        .unwrap_or_else(|| default_publish_name(&args.file, &args.version));

    // Resolve types first: everything after this point writes to the server,
    // and a type rejected mid-sequence strands a module plus its artifact.
    let ds_type = match fetch_type_catalogue(c).await {
        Ok(cat) => resolve_publish_types(&cat, &args.module_type, args.ds_type.as_deref())?,
        Err(e) => {
            // Older server, or the catalogue is unreachable — fall back to the
            // pre-validation behaviour rather than refusing to publish.
            eprintln!(
                "warning: could not read the server's type catalogue ({e:#}); skipping type validation"
            );
            args.ds_type
                .clone()
                .unwrap_or_else(|| args.module_type.clone())
        }
    };
    if args.ds_type.is_none() && ds_type != args.module_type {
        eprintln!(
            "distribution set type: {ds_type} (derived from module type {})",
            args.module_type
        );
    }

    check_publish_signature(c, &args.module_type, &args.file).await?;

    let module = api::modules::create(
        c,
        &SmCreate {
            name: name.clone(),
            version: args.version.clone(),
            module_type: args.module_type.clone(),
            vendor: args.vendor,
            description: None,
        },
    )
    .await?;
    eprintln!("created module {} ({name})", module.id);

    eprintln!("uploading {}...", args.file.display());
    let artifact = match api::modules::artifact_upload(c, module.id, &args.file).await {
        Ok(a) => a,
        Err(e) => return Err(discard_module(c, module.id, e).await),
    };
    eprintln!(
        "uploaded artifact {} ({} bytes, sha256 {} verified)",
        artifact.id, artifact.size, artifact.hashes.sha256
    );

    let ds = match api::distribution_sets::create(
        c,
        &DsCreate {
            name: name.clone(),
            version: args.version,
            ds_type,
            description: None,
            required_migration_step: false,
            modules: vec![ModuleRef { id: module.id }],
        },
    )
    .await
    {
        Ok(ds) => ds,
        Err(e) => return Err(discard_module(c, module.id, e).await),
    };

    if json {
        return print_json(
            &serde_json::json!({"module": module, "artifact": artifact, "distributionSet": ds}),
        );
    }
    println!(
        "published {name}:{} — module {}, distribution set {}",
        ds.version, module.id, ds.id
    );
    Ok(())
}

// ---------------------------------------------------------------------
// action
// ---------------------------------------------------------------------

#[derive(Subcommand)]
pub enum ActionCmd {
    List {
        #[arg(short = 'q', long)]
        query: Option<String>,
        #[arg(long)]
        active: bool,
    },
    Status {
        controller_id: String,
        action_id: i64,
    },
    Cancel {
        controller_id: String,
        action_id: i64,
        #[arg(long)]
        force: bool,
    },
    Force {
        controller_id: String,
        action_id: i64,
    },
}

pub async fn action(c: &Client, cmd: ActionCmd, json: bool) -> Result<()> {
    match cmd {
        ActionCmd::List { query, active } => {
            let q = match (query, active) {
                (Some(q), _) => Some(q),
                (None, true) => Some("active==true".to_string()),
                (None, false) => None,
            };
            let args = ListArgs {
                q,
                ..Default::default()
            };
            let page = api::actions::list_all(c, &args).await?;
            if json {
                return print_json(&page);
            }
            let rows = page
                .content
                .iter()
                .map(|a| {
                    vec![
                        a.id.to_string(),
                        opt(&a.target),
                        a.status.clone(),
                        a.detail_status.clone(),
                    ]
                })
                .collect::<Vec<_>>();
            table(&["ID", "TARGET", "STATUS", "DETAIL"], &rows);
        }
        ActionCmd::Status {
            controller_id,
            action_id,
        } => {
            let history = api::actions::status_history(c, &controller_id, action_id).await?;
            if json {
                return print_json(&history);
            }
            for s in history {
                println!(
                    "{}  {:<10}  {}{}",
                    s.reported_at,
                    s.status_type,
                    s.code.map(|c| format!("[{c}] ")).unwrap_or_default(),
                    s.messages.join("; ")
                );
            }
        }
        ActionCmd::Cancel {
            controller_id,
            action_id,
            force,
        } => {
            api::actions::cancel(c, &controller_id, action_id, force).await?;
            println!("cancelled action {action_id}");
        }
        ActionCmd::Force {
            controller_id,
            action_id,
        } => {
            let a = api::actions::force(c, &controller_id, action_id).await?;
            if json {
                return print_json(&a);
            }
            println!("action {} forced", a.id);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------

#[derive(Subcommand)]
pub enum RolloutCmd {
    /// List rollouts with their status and progress
    List,
    /// Show one rollout with its targets counted by outcome
    Get { id: i64 },
    /// Create a rollout. It starts `ready` (or `waiting_for_approval`); run
    /// `rollout start` to begin deploying.
    Create(RolloutCreateArgs),
    /// Start a ready rollout
    Start { id: i64 },
    /// Pause a running rollout; groups stop progressing, in-flight actions
    /// carry on
    Pause { id: i64 },
    /// Resume a paused rollout
    Resume { id: i64 },
    /// Stop a rollout and soft-cancel its in-flight actions. Terminal — and
    /// the only way a dynamic rollout ever ends.
    Stop {
        id: i64,
        /// Skip the confirmation prompt.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Approve a rollout awaiting approval, releasing it to be started.
    Approve {
        id: i64,
        /// Note recorded with the decision.
        #[arg(long)]
        remark: Option<String>,
    },
    /// Deny a rollout awaiting approval. Terminal — a denied rollout can only
    /// be deleted, so re-run the rollout creation to try again.
    Deny {
        id: i64,
        /// Note recorded with the decision.
        #[arg(long)]
        remark: Option<String>,
    },
    /// Delete a rollout in any state. Its in-flight actions are cancelled at
    /// once, without waiting for devices to confirm.
    Delete {
        id: i64,
        /// Skip the confirmation prompt.
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

/// `RolloutCreate` with its nested conditions and dynamic-group template
/// flattened into scalar flags, so creating a rollout needs no hand-written
/// JSON.
#[derive(clap::Args)]
pub struct RolloutCreateArgs {
    name: String,
    /// Distribution set to deploy
    #[arg(long)]
    ds: i64,
    /// FIQL query selecting the targets, e.g. `tag==prod`
    #[arg(long)]
    filter: String,
    /// Number of static groups the matching targets are split into; 0, with
    /// `--dynamic` and `--dynamic-count`, for a pure dynamic rollout
    #[arg(long)]
    groups: i64,
    /// Percent of a group that must succeed before the next one starts
    #[arg(long)]
    success: u8,
    /// Percent of a group failing that pauses the rollout
    #[arg(long)]
    error: Option<u8>,
    /// forced (default) | soft | timeforced | downloadonly
    #[arg(long = "type")]
    rollout_type: Option<String>,
    /// `timeforced` deadline, in epoch milliseconds
    #[arg(long)]
    forcetime: Option<i64>,
    #[arg(long)]
    description: Option<String>,
    /// Keep absorbing targets that start matching the filter later, into a
    /// trailing group that runs until `rollout stop`
    #[arg(long)]
    dynamic: bool,
    /// Appended to each dynamic group's name, e.g. `-dynamic`
    // Hyphen values allowed: the usual suffix starts with one, and clap would
    // otherwise read `-dynamic` as a flag.
    #[arg(long, requires = "dynamic", allow_hyphen_values = true)]
    dynamic_suffix: Option<String>,
    /// Targets one dynamic group takes before the next opens (default: the
    /// size of the last static group; required with `--groups 0`)
    #[arg(long, requires = "dynamic")]
    dynamic_count: Option<i64>,
}

impl RolloutCreateArgs {
    fn into_body(self) -> RolloutCreate {
        let threshold = |pct: u8| RolloutCondition {
            condition: "THRESHOLD".into(),
            expression: pct.to_string(),
        };
        let template = (self.dynamic_suffix.is_some() || self.dynamic_count.is_some()).then_some(
            DynamicRolloutGroupTemplate {
                name_suffix: self.dynamic_suffix,
                target_count: self.dynamic_count,
            },
        );
        RolloutCreate {
            name: self.name,
            description: self.description,
            distribution_set_id: self.ds,
            target_filter_query: self.filter,
            amount_groups: self.groups,
            success_condition: threshold(self.success),
            error_condition: self.error.map(threshold),
            rollout_type: self.rollout_type,
            forcetime: self.forcetime,
            dynamic: self.dynamic,
            dynamic_group_template: template,
        }
    }
}

pub async fn rollout(c: &Client, cmd: RolloutCmd, json: bool) -> Result<()> {
    match cmd {
        RolloutCmd::List => {
            // Oldest first, unlike the TUI: scripts may depend on the order.
            let args = ListArgs {
                limit: Some(50),
                ..Default::default()
            };
            let rollouts = api::rollouts::list(c, &args).await?.content;
            if json {
                return print_json(&rollouts);
            }
            let rows = rollouts
                .iter()
                .map(|r| {
                    vec![
                        r.id.to_string(),
                        r.name.clone(),
                        r.status.clone(),
                        format!(
                            "{}/{}",
                            r.total_targets_per_status.finished, r.total_targets
                        ),
                        // A dynamic rollout runs until it is stopped, so its
                        // "running" means something different from a static
                        // one's — worth a column of its own.
                        if r.dynamic { "yes".into() } else { "-".into() },
                        opt(&r.approve_decided_by),
                    ]
                })
                .collect::<Vec<_>>();
            table(
                &["ID", "NAME", "STATUS", "FINISHED", "DYNAMIC", "DECIDED BY"],
                &rows,
            );
        }
        RolloutCmd::Get { id } => {
            let r = api::rollouts::get(c, id).await?;
            if json {
                return print_json(&r);
            }
            let s = &r.total_targets_per_status;
            println!("id           {}", r.id);
            println!("name         {}", r.name);
            println!("description  {}", opt(&r.description));
            println!("status       {}", r.status);
            println!("ds           {}", r.distribution_set_id);
            println!("filter       {}", r.target_filter_query);
            println!("type         {}", r.rollout_type);
            println!("dynamic      {}", r.dynamic);
            println!("targets      {}", r.total_targets);
            println!(
                "  notstarted {}  scheduled {}  running {}  finished {}  error {}  cancelled {}",
                s.notstarted, s.scheduled, s.running, s.finished, s.error, s.cancelled
            );
            println!("decided by   {}", opt(&r.approve_decided_by));
        }
        RolloutCmd::Create(args) => {
            let r = api::rollouts::create(c, &args.into_body()).await?;
            if json {
                return print_json(&r);
            }
            println!(
                "created rollout {} ({}) — {} targets, now {}",
                r.id, r.name, r.total_targets, r.status
            );
        }
        RolloutCmd::Start { id } => lifecycle_rollout(c, id, "start", json).await?,
        RolloutCmd::Pause { id } => lifecycle_rollout(c, id, "pause", json).await?,
        RolloutCmd::Resume { id } => lifecycle_rollout(c, id, "resume", json).await?,
        RolloutCmd::Stop { id, yes } => {
            // Fetch first so the prompt names the rollout, and a wrong id
            // 404s before anything is cancelled.
            let r = api::rollouts::get(c, id).await?;
            let question = format!(
                "stop rollout {} ({}) and cancel its in-flight updates? this cannot be undone.",
                r.id, r.name
            );
            if !yes && !confirm(&question)? {
                println!("aborted");
                return Ok(());
            }
            lifecycle_rollout(c, id, "stop", json).await?;
        }
        RolloutCmd::Delete { id, yes } => {
            let r = api::rollouts::get(c, id).await?;
            let question = format!(
                "delete rollout {} ({}) and cancel its in-flight updates now? this cannot be undone.",
                r.id, r.name
            );
            if !yes && !confirm(&question)? {
                println!("aborted");
                return Ok(());
            }
            api::rollouts::delete(c, id).await?;
            println!("deleted rollout {} ({})", r.id, r.name);
        }
        RolloutCmd::Approve { id, remark } => {
            decide_rollout(c, id, true, remark.as_deref(), json).await?;
        }
        RolloutCmd::Deny { id, remark } => {
            decide_rollout(c, id, false, remark.as_deref(), json).await?;
        }
    }
    Ok(())
}

/// The endpoints answer 204 with no body, so re-read the rollout to report
/// what it actually became rather than asserting the decision took.
async fn decide_rollout(
    c: &Client,
    id: i64,
    approve: bool,
    remark: Option<&str>,
    json: bool,
) -> Result<()> {
    api::rollouts::decide(c, id, approve, remark).await?;
    let r = api::rollouts::get(c, id).await?;
    if json {
        return print_json(&r);
    }
    println!("rollout {} is now {}", r.id, r.status);
    Ok(())
}

/// Same re-read as `decide_rollout`: `stop` in particular may land in
/// `stopping` rather than `stopped`, and that is worth reporting as-is.
async fn lifecycle_rollout(c: &Client, id: i64, verb: &str, json: bool) -> Result<()> {
    api::rollouts::lifecycle(c, id, verb).await?;
    let r = api::rollouts::get(c, id).await?;
    if json {
        return print_json(&r);
    }
    println!("rollout {} is now {}", r.id, r.status);
    Ok(())
}

// status
// ---------------------------------------------------------------------

pub async fn status(c: &Client, json: bool) -> Result<()> {
    let s = api::system::statistics(c).await?;
    if json {
        return print_json(&s);
    }
    println!("targets              {}", s.total_targets);
    println!("distribution sets    {}", s.total_distribution_sets);
    println!("software modules     {}", s.total_software_modules);
    println!("actions              {}", s.total_actions);
    println!("rollouts             {}", s.total_rollouts);
    println!("active actions       {}", s.active_actions);
    for (k, v) in &s.targets_by_status {
        println!("  {k:<12} {v}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::path::Path;

    #[test]
    fn pick_key_by_id_or_unique_hash_prefix() {
        let k = |id: i64, hash: &str| SmTypeKeyRest {
            id,
            algorithm: "ed25519".into(),
            key_hash: hash.into(),
            pem: String::new(),
            created_at: 0,
            links: serde_json::Value::Null,
        };
        let keys = [k(1, "abc1"), k(2, "abc2"), k(3, "ffee")];
        assert_eq!(pick_key(&keys, "2").unwrap().id, 2);
        assert_eq!(pick_key(&keys, "FFE").unwrap().id, 3);
        assert_eq!(pick_key(&keys, "abc2").unwrap().id, 2);
        let err = pick_key(&keys, "abc").unwrap_err().to_string();
        assert!(err.contains("matches 2 keys"), "{err}");
        assert!(pick_key(&keys, "9").is_err());
    }

    #[test]
    fn check_publish_file_refuses_a_missing_path_and_a_directory() {
        let dir = std::env::temp_dir();
        let missing = dir.join("raptor-cli-no-such-file.swu");
        let err = check_publish_file(&missing).unwrap_err().to_string();
        assert!(err.contains("cannot read"), "{err}");
        let err = check_publish_file(&dir).unwrap_err().to_string();
        assert!(err.contains("not a file"), "{err}");
    }

    #[test]
    fn check_publish_file_accepts_a_regular_file() {
        let path = std::env::temp_dir().join(format!("raptor-cli-{}.swu", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let ok = check_publish_file(&path);
        std::fs::remove_file(&path).unwrap();
        ok.unwrap();
    }

    #[test]
    fn default_publish_name_strips_version_suffix() {
        assert_eq!(
            default_publish_name(Path::new("myapp-1.2.3.swu"), "1.2.3"),
            "myapp"
        );
    }

    #[test]
    fn default_publish_name_falls_back_to_stem() {
        // version doesn't match the filename's suffix — fall back rather than error.
        assert_eq!(
            default_publish_name(Path::new("firmware.bin"), "1.2.3"),
            "firmware"
        );
    }

    /// The catalogue raptor seeds by default (see the initial migration).
    fn seeded() -> TypeCatalogue {
        TypeCatalogue {
            module_types: ["os", "firmware", "runtime", "application"]
                .map(String::from)
                .to_vec(),
            ds_types: vec![
                ("os".into(), vec!["os".into()]),
                ("os_app".into(), vec!["os".into()]),
                ("app".into(), vec!["application".into()]),
            ],
        }
    }

    #[test]
    fn ds_type_derives_from_an_exact_key_match() {
        // `os` and `os_app` both make module type `os` mandatory; the exact
        // key match settles it, which is also the pre-existing behaviour.
        assert_eq!(resolve_publish_types(&seeded(), "os", None).unwrap(), "os");
    }

    #[test]
    fn ds_type_derives_from_the_mandatory_composition() {
        // No DS type is keyed `application`; `app` is the only one requiring it.
        assert_eq!(
            resolve_publish_types(&seeded(), "application", None).unwrap(),
            "app"
        );
    }

    #[test]
    fn underivable_ds_type_asks_for_the_flag_instead_of_guessing() {
        // Nothing requires a `firmware` module, so any guess would build an
        // incomplete set that only fails later, at assign time.
        let e = resolve_publish_types(&seeded(), "firmware", None).unwrap_err();
        assert!(e.to_string().contains("--ds-type"), "{e}");
        assert!(e.to_string().contains("os_app"), "{e}");
    }

    #[test]
    fn a_module_type_is_rejected_where_a_ds_type_belongs() {
        // The reported failure: `--type application` used for both, caught
        // client-side now instead of after the artifact upload.
        let e = resolve_publish_types(&seeded(), "os", Some("application")).unwrap_err();
        let msg = e.to_string();
        assert!(
            msg.contains("unknown distribution-set type 'application'"),
            "{msg}"
        );
        assert!(msg.contains("os, os_app, app"), "{msg}");
        assert!(msg.contains("--module-type"), "{msg}");
    }

    #[test]
    fn an_unknown_module_type_names_both_vocabularies() {
        let e = resolve_publish_types(&seeded(), "app", None).unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("unknown software-module type 'app'"), "{msg}");
        assert!(msg.contains("os, firmware, runtime, application"), "{msg}");
        assert!(msg.contains("--ds-type"), "{msg}");
    }

    #[derive(clap::Parser)]
    struct DsOnly {
        #[command(subcommand)]
        cmd: DsCmd,
    }

    fn parse_invalidate(args: &[&str]) -> (bool, CancelActions, bool) {
        let mut argv = vec!["raptorctl", "invalidate"];
        argv.extend_from_slice(args);
        match DsOnly::parse_from(argv).cmd {
            DsCmd::Invalidate {
                cancel_rollouts,
                cancel_actions,
                yes,
                ..
            } => (cancel_rollouts, cancel_actions, yes),
            _ => panic!("parsed the wrong subcommand"),
        }
    }

    #[test]
    fn bare_invalidate_takes_the_safe_path() {
        // The destructive behaviour is opt-in: a bare invalidate leaves
        // in-flight actions and rollouts alone, and still asks on a TTY.
        assert_eq!(
            parse_invalidate(&["7"]),
            (false, CancelActions::None, false),
            "bare `ds invalidate` must not cancel anything"
        );
    }

    #[test]
    fn cancel_actions_use_the_servers_vocabulary() {
        // The invalidate endpoint validates against none|soft|force and 400s
        // on anything else — `forced` is the *assignment* vocabulary.
        assert_eq!(CancelActions::None.as_str(), "none");
        assert_eq!(CancelActions::Soft.as_str(), "soft");
        assert_eq!(CancelActions::Force.as_str(), "force");
        assert_eq!(
            parse_invalidate(&["7", "--cancel-actions", "forced"]).1,
            CancelActions::Force
        );
    }

    #[derive(clap::Parser)]
    struct RolloutOnly {
        #[command(subcommand)]
        cmd: RolloutCmd,
    }

    fn parse_rollout(args: &[&str]) -> Result<RolloutCmd, clap::Error> {
        let mut argv = vec!["raptorctl"];
        argv.extend_from_slice(args);
        RolloutOnly::try_parse_from(argv).map(|r| r.cmd)
    }

    #[test]
    fn rollout_create_flags_build_the_hawkbit_body() {
        // The #149 reproduction, minus the hand-written JSON.
        let cmd = parse_rollout(&[
            "create",
            "fleet",
            "--ds",
            "16",
            "--filter",
            "tag==rpi5;tag==phenotyping",
            "--groups",
            "1",
            "--success",
            "50",
            "--dynamic",
            "--dynamic-suffix",
            "-dynamic",
            "--dynamic-count",
            "5",
        ])
        .unwrap();
        let RolloutCmd::Create(args) = cmd else {
            panic!("parsed the wrong subcommand")
        };
        assert_eq!(
            serde_json::to_value(args.into_body()).unwrap(),
            serde_json::json!({
                "name": "fleet",
                "distributionSetId": 16,
                "targetFilterQuery": "tag==rpi5;tag==phenotyping",
                "amountGroups": 1,
                "successCondition": {"condition": "THRESHOLD", "expression": "50"},
                "dynamic": true,
                "dynamicGroupTemplate": {"nameSuffix": "-dynamic", "targetCount": 5}
            })
        );
    }

    #[test]
    fn a_dynamic_template_without_dynamic_fails_locally() {
        // The server 400s on this too; the point is failing before the trip.
        for flag in [["--dynamic-suffix", "-d"], ["--dynamic-count", "5"]] {
            let mut argv = vec![
                "create",
                "r",
                "--ds",
                "1",
                "--filter",
                "id==*",
                "--groups",
                "1",
                "--success",
                "50",
            ];
            argv.extend_from_slice(&flag);
            let e = parse_rollout(&argv).err().expect("must be rejected");
            assert_eq!(e.kind(), clap::error::ErrorKind::MissingRequiredArgument);
            assert!(e.to_string().contains("--dynamic"), "{e}");
        }
    }

    #[test]
    fn bare_stop_asks_first() {
        assert!(matches!(
            parse_rollout(&["stop", "3"]).unwrap(),
            RolloutCmd::Stop { id: 3, yes: false }
        ));
    }

    #[test]
    fn bare_delete_asks_first() {
        assert!(matches!(
            parse_rollout(&["delete", "3"]).unwrap(),
            RolloutCmd::Delete { id: 3, yes: false }
        ));
    }

    #[test]
    fn an_explicit_ds_type_is_taken_as_given() {
        assert_eq!(
            resolve_publish_types(&seeded(), "application", Some("os_app")).unwrap(),
            "os_app"
        );
    }

    #[derive(clap::Parser)]
    struct UserOnly {
        #[command(subcommand)]
        cmd: UserCmd,
    }

    #[test]
    fn user_set_flags() {
        let parse = |a: &[&str]| UserOnly::try_parse_from([&["raptorctl"], a].concat());
        let Ok(UserOnly {
            cmd:
                UserCmd::Set {
                    role,
                    enable,
                    disable,
                    ..
                },
        }) = parse(&["set", "bob", "--role", "read_only", "--disable"])
        else {
            panic!("set should parse");
        };
        assert_eq!(role, Some(RoleArg::ReadOnly));
        assert!(!enable && disable);
        assert!(parse(&["set", "bob", "--enable", "--disable"]).is_err());
    }
}
