use std::io::{self, Write};
use std::process::ExitCode;

use chrono::Utc;
use xboard_core::CoreContext;
use xboard_core::config::EnvConfig;
use xboard_core::ops_cli::InstallOptions;

fn print_usage() {
    println!(
        r#"Xboard Operations CLI (`xboard-cli`)

USAGE:
  xboard-cli <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
  install [--email <email>] [--password <password>] [--secure-path <path>] [--server-token <token>]
      Run PostgreSQL migrations, initialize `secure_path` & `server_token`, and create/update the admin account.

  reset-password <email> [password]
      Reset a user's password with Argon2id and revoke existing sessions.

  reset-user [--yes|-y]
      Rotate `uuid` and subscription `token` for all users.

  clear-user
      Delete inactive non-admin accounts with zero traffic quota and no login history.

  check-server
      Inspect top-level nodes whose last heartbeat exceeds 1800s and send Telegram offline alerts.

  migrate-from-v2b --input <bundle.json> [--overwrite-settings]
      Import legacy V2Board / Xboard JSON data bundle into PostgreSQL.

  help
      Print this usage information.
"#
    );
}

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Help,
    Install {
        email: Option<String>,
        password: Option<String>,
        secure_path: Option<String>,
        server_token: Option<String>,
    },
    ResetPassword {
        email: String,
        password: Option<String>,
    },
    ResetUser {
        yes: bool,
    },
    ClearUser,
    CheckServer,
    MigrateFromV2b {
        input_path: String,
        overwrite_settings: bool,
    },
}

fn parse_cli_args(args: &[String]) -> Result<CliCommand, String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Ok(CliCommand::Help);
    };

    match cmd {
        "help" | "--help" | "-h" => Ok(CliCommand::Help),
        "install" | "xboard:install" => {
            let mut email = None;
            let mut password = None;
            let mut secure_path = None;
            let mut server_token = None;
            let mut idx = 1usize;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--email" | "-e" => {
                        idx += 1;
                        email = Some(
                            args.get(idx)
                                .ok_or_else(|| "Missing value for --email".to_string())?
                                .clone(),
                        );
                    }
                    "--password" | "-p" => {
                        idx += 1;
                        password = Some(
                            args.get(idx)
                                .ok_or_else(|| "Missing value for --password".to_string())?
                                .clone(),
                        );
                    }
                    "--secure-path" => {
                        idx += 1;
                        secure_path = Some(
                            args.get(idx)
                                .ok_or_else(|| "Missing value for --secure-path".to_string())?
                                .clone(),
                        );
                    }
                    "--server-token" => {
                        idx += 1;
                        server_token = Some(
                            args.get(idx)
                                .ok_or_else(|| "Missing value for --server-token".to_string())?
                                .clone(),
                        );
                    }
                    "--help" | "-h" => return Ok(CliCommand::Help),
                    unknown => return Err(format!("Unknown option for install: {unknown}")),
                }
                idx += 1;
            }
            Ok(CliCommand::Install {
                email,
                password,
                secure_path,
                server_token,
            })
        }
        "reset-password" | "reset:password" => {
            let email = args
                .get(1)
                .ok_or_else(|| "Usage: xboard-cli reset-password <email> [password]".to_string())?
                .clone();
            let password = args.get(2).cloned();
            Ok(CliCommand::ResetPassword { email, password })
        }
        "reset-user" | "reset:user" => {
            let yes = args[1..].iter().any(|a| a == "--yes" || a == "-y");
            Ok(CliCommand::ResetUser { yes })
        }
        "clear-user" | "clear:user" => Ok(CliCommand::ClearUser),
        "check-server" | "check:server" => Ok(CliCommand::CheckServer),
        "migrate-from-v2b" | "migrateFromV2b" => {
            let mut input_path = None;
            let mut overwrite_settings = false;
            let mut idx = 1usize;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--input" | "-i" => {
                        idx += 1;
                        input_path = Some(
                            args.get(idx)
                                .ok_or_else(|| "Missing value for --input".to_string())?
                                .clone(),
                        );
                    }
                    "--overwrite-settings" => {
                        overwrite_settings = true;
                    }
                    "--help" | "-h" => return Ok(CliCommand::Help),
                    other if !other.starts_with('-') && input_path.is_none() => {
                        input_path = Some(other.to_string());
                    }
                    unknown => {
                        return Err(format!("Unknown option for migrate-from-v2b: {unknown}"));
                    }
                }
                idx += 1;
            }
            let input_path = input_path.ok_or_else(|| {
                "Usage: xboard-cli migrate-from-v2b --input <bundle.json> [--overwrite-settings]"
                    .to_string()
            })?;
            Ok(CliCommand::MigrateFromV2b {
                input_path,
                overwrite_settings,
            })
        }
        other => Err(format!("Unknown subcommand: {other}")),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let _ = dotenvy::dotenv();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();

    let parsed = match parse_cli_args(&raw_args) {
        Ok(cmd) => cmd,
        Err(msg) => {
            eprintln!("Error: {msg}\n");
            print_usage();
            return ExitCode::from(2);
        }
    };

    if parsed == CliCommand::Help {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let env_cfg = match EnvConfig::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("Failed to load environment configuration: {err}");
            return ExitCode::FAILURE;
        }
    };

    let core = match CoreContext::bootstrap(env_cfg).await {
        Ok(c) => c,
        Err(err) => {
            eprintln!("Failed to bootstrap Xboard core services: {err}");
            return ExitCode::FAILURE;
        }
    };

    let outcome: anyhow::Result<()> = async {
        match parsed {
            CliCommand::Help => {}
            CliCommand::Install {
                email,
                password,
                secure_path,
                server_token,
            } => {
                let summary = core
                    .ops_cli
                    .install(InstallOptions {
                        email,
                        password,
                        secure_path,
                        server_token,
                    })
                    .await?;
                println!("🎉 Xboard Rust 初始化完成！");
                println!("管理员 ID   : {}", summary.admin_user_id);
                println!("管理员邮箱  : {}", summary.admin_email);
                println!("管理员密码  : {}", summary.admin_password);
                println!("后台安全路径: /{}", summary.secure_path);
                println!("节点通信密钥: {}", summary.server_token);
            }
            CliCommand::ResetPassword { email, password } => {
                let summary = core
                    .ops_cli
                    .reset_password(&email, password.as_deref())
                    .await?;
                println!("!!!重置成功!!!");
                println!("用户邮箱：{}", summary.email);
                println!("新密码为：{}，请尽快登录修改密码。", summary.new_password);
            }
            CliCommand::ResetUser { yes } => {
                if !yes {
                    print!("确定要重置所有用户安全信息（UUID 与订阅 Token）吗？[y/N]: ");
                    io::stdout().flush()?;
                    let mut answer = String::new();
                    io::stdin().read_line(&mut answer)?;
                    if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                        println!("已取消操作。");
                        return Ok(());
                    }
                }
                let summary = core.ops_cli.reset_all_users().await?;
                for email in &summary.emails {
                    println!("已重置用户 {email} 的安全信息");
                }
                println!("共重置 {} 位用户的安全信息。", summary.affected_count);
            }
            CliCommand::ClearUser => {
                let summary = core.ops_cli.clear_inactive_users().await?;
                println!("已删除 {} 位没有任何数据的无效用户。", summary.deleted_count);
            }
            CliCommand::CheckServer => {
                let summary = core
                    .ops_cli
                    .check_offline_servers(Utc::now().timestamp())
                    .await?;
                println!(
                    "已巡检 {} 个主节点，触发掉线通知 {} 个。",
                    summary.checked_count,
                    summary.offline_alerted.len()
                );
                for item in &summary.offline_alerted {
                    println!(
                        "  - [{}] {} ({}) last_check_at={}",
                        item.server_type, item.name, item.host, item.last_check_at
                    );
                }
            }
            CliCommand::MigrateFromV2b {
                input_path,
                overwrite_settings,
            } => {
                let raw_json = tokio::fs::read_to_string(&input_path).await?;
                let summary = core
                    .ops_cli
                    .migrate_from_v2b(&raw_json, overwrite_settings)
                    .await?;
                println!("🎉 V2Board / Xboard 数据清洗导入完成！");
                println!("导入系统配置: {} 项", summary.settings_imported);
                println!("导入权限分组: {} 个", summary.groups_imported);
                println!("导入订阅套餐: {} 个", summary.plans_imported);
                println!("导入代理节点: {} 个", summary.servers_imported);
                println!("导入用户账户: {} 位", summary.users_imported);
            }
        }
        Ok(())
    }
    .await;

    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Command failed: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_commands_preserve_leading_dashes_and_password_characters() {
        let email = "-root+ops@internal";
        let password = "-6空 格!";
        let install_args = ["install", "--email", email, "--password", password].map(str::to_owned);
        assert_eq!(
            parse_cli_args(&install_args).expect("parse install credentials"),
            CliCommand::Install {
                email: Some(email.to_owned()),
                password: Some(password.to_owned()),
                secure_path: None,
                server_token: None,
            }
        );

        let reset_args = ["reset-password", email, password].map(str::to_owned);
        assert_eq!(
            parse_cli_args(&reset_args).expect("parse reset credentials"),
            CliCommand::ResetPassword {
                email: email.to_owned(),
                password: Some(password.to_owned()),
            }
        );
    }

    #[test]
    fn cli_parser_supports_all_subcommands_and_legacy_aliases() {
        let install = parse_cli_args(&[
            "install".to_string(),
            "--email".to_string(),
            "root@xboard.io".to_string(),
            "--secure-path".to_string(),
            "ops888".to_string(),
        ])
        .expect("parse install");
        assert_eq!(
            install,
            CliCommand::Install {
                email: Some("root@xboard.io".to_string()),
                password: None,
                secure_path: Some("ops888".to_string()),
                server_token: None,
            }
        );

        let reset_pw = parse_cli_args(&[
            "reset:password".to_string(),
            "admin@demo.com".to_string(),
            "NewSecret123".to_string(),
        ])
        .expect("parse reset:password");
        assert_eq!(
            reset_pw,
            CliCommand::ResetPassword {
                email: "admin@demo.com".to_string(),
                password: Some("NewSecret123".to_string()),
            }
        );

        let reset_u = parse_cli_args(&["reset-user".to_string(), "-y".to_string()])
            .expect("parse reset-user");
        assert_eq!(reset_u, CliCommand::ResetUser { yes: true });

        assert_eq!(
            parse_cli_args(&["clear:user".to_string()]).expect("parse clear:user"),
            CliCommand::ClearUser
        );
        assert_eq!(
            parse_cli_args(&["check-server".to_string()]).expect("parse check-server"),
            CliCommand::CheckServer
        );

        let mig = parse_cli_args(&[
            "migrate-from-v2b".to_string(),
            "--input".to_string(),
            "dump.json".to_string(),
            "--overwrite-settings".to_string(),
        ])
        .expect("parse migrate-from-v2b");
        assert_eq!(
            mig,
            CliCommand::MigrateFromV2b {
                input_path: "dump.json".to_string(),
                overwrite_settings: true,
            }
        );
    }
}
