//! `os` module: platform information exposed by LLRT's `llrt_os`.

use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use super::{number_argument, set, set_method};

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let os = realm.object();
    set(
        &os,
        "EOL",
        JsValue::string(if cfg!(windows) { "\r\n" } else { "\n" }),
    );
    set(
        &os,
        "devNull",
        JsValue::string(if cfg!(windows) {
            "\\\\.\\nul"
        } else {
            "/dev/null"
        }),
    );
    set_method(realm, &os, "platform", 0, |_, _, _| {
        Ok(JsValue::string(platform()))
    });
    set_method(realm, &os, "arch", 0, |_, _, _| Ok(JsValue::string(arch())));
    set_method(realm, &os, "type", 0, |_, _, _| {
        Ok(JsValue::string(os_type()))
    });
    set_method(realm, &os, "release", 0, |_, _, _| {
        Ok(JsValue::string(release()))
    });
    set_method(realm, &os, "version", 0, |_, _, _| {
        Ok(JsValue::string(version()))
    });
    set_method(realm, &os, "endianness", 0, |_, _, _| {
        Ok(JsValue::string(endianness()))
    });

    set_method(realm, &os, "homedir", 0, |realm, _, _| {
        Ok(JsValue::string(home_dir(realm)?))
    });
    set_method(realm, &os, "tmpdir", 0, |realm, _, _| {
        Ok(JsValue::string(
            std::env::temp_dir()
                .to_str()
                .ok_or_else(|| realm.type_error("invalid temporary directory"))?
                .to_string(),
        ))
    });
    set_method(realm, &os, "hostname", 0, |_, _, _| {
        Ok(JsValue::string(
            sysinfo::System::host_name().unwrap_or_default(),
        ))
    });
    set_method(realm, &os, "availableParallelism", 0, |_, _, _| {
        let count = std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(1);
        Ok(JsValue::number(count as f64))
    });
    set_method(realm, &os, "uptime", 0, |_, _, _| {
        Ok(JsValue::number(
            sysinfo::System::uptime().unwrap_or_default() as f64,
        ))
    });
    set_method(realm, &os, "freemem", 0, |_, _, _| {
        Ok(JsValue::number(free_memory() as f64))
    });
    set_method(realm, &os, "totalmem", 0, |_, _, _| {
        Ok(JsValue::number(total_memory() as f64))
    });
    set_method(realm, &os, "machine", 0, |_, _, _| {
        Ok(JsValue::string(sysinfo::System::cpu_arch()))
    });
    set_method(realm, &os, "loadavg", 0, |realm, _, _| {
        let load = sysinfo::System::load_average().unwrap_or_default();
        let values = vec![
            JsValue::number(load.one),
            JsValue::number(load.five),
            JsValue::number(load.fifteen),
        ];
        Ok(JsValue::Object(realm.array(values)))
    });
    set_method(realm, &os, "cpus", 0, |realm, _, _| {
        let mut system = sysinfo::System::new()
            .map_err(|_| realm.type_error("failed to initialize system information"))?;
        system.refresh_cpu_all();
        let mut cpus = Vec::with_capacity(system.cpus().len());
        for cpu in system.cpus() {
            let object = realm.object();
            set(&object, "model", JsValue::string(cpu.brand()));
            set(&object, "speed", JsValue::number(cpu.frequency() as f64));
            let times = realm.object();
            for name in ["user", "nice", "sys", "idle", "irq"] {
                set(&times, name, JsValue::Int(0));
            }
            set(&object, "times", JsValue::Object(times));
            cpus.push(JsValue::Object(object));
        }
        Ok(JsValue::Object(realm.array(cpus)))
    });
    set_method(realm, &os, "userInfo", 0, |realm, _, _| {
        let user = realm.object();
        set(
            &user,
            "username",
            JsValue::string(
                std::env::var("USERNAME")
                    .or_else(|_| std::env::var("USER"))
                    .unwrap_or_default(),
            ),
        );
        #[cfg(windows)]
        {
            set(&user, "uid", JsValue::Int(-1));
            set(&user, "gid", JsValue::Int(-1));
        }
        #[cfg(not(windows))]
        {
            set(&user, "uid", JsValue::Int(0));
            set(&user, "gid", JsValue::Int(0));
        }
        set(
            &user,
            "shell",
            match std::env::var("SHELL") {
                Ok(shell) if cfg!(not(windows)) => JsValue::string(shell),
                _ => JsValue::Null,
            },
        );
        set(&user, "homedir", JsValue::string(home_dir(realm)?));
        Ok(JsValue::Object(user))
    });
    set_method(realm, &os, "getPriority", 2, |realm, _, arguments| {
        let _ = number_argument(realm, arguments, 0, 0.0)?;
        Ok(JsValue::Int(0))
    });
    set_method(realm, &os, "setPriority", 2, |realm, _, arguments| {
        let priority = number_argument(realm, arguments, 1, 0.0)?;
        #[cfg(windows)]
        {
            let _ = priority;
            Err(realm.syntax_error("setPriority is not implemented."))
        }
        #[cfg(not(windows))]
        {
            if !(-20.0..=19.0).contains(&priority) {
                return Err(realm.range_error(
                    "The value of `priority` is out of range. It must be >= -20 && <= 19.",
                ));
            }
            let _ = number_argument(realm, arguments, 0, 0.0)?;
            Ok(JsValue::Undefined)
        }
    });
    set_method(realm, &os, "networkInterfaces", 0, |realm, _, _| {
        Ok(network_interfaces(realm))
    });
    JsValue::Object(os)
}

fn platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        "linux" => "linux",
        "freebsd" => "freebsd",
        "android" => "android",
        other => other,
    }
}

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        "arm" => "arm",
        "riscv64" => "riscv64",
        "s390x" => "s390x",
        other => other,
    }
}

fn os_type() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows_NT",
        "macos" => "Darwin",
        "linux" => "Linux",
        other => other,
    }
}

fn release() -> String {
    sysinfo::System::kernel_version().unwrap_or_default()
}

fn version() -> String {
    sysinfo::System::long_os_version()
        .or_else(|_| sysinfo::System::os_version())
        .unwrap_or_default()
}

fn endianness() -> &'static str {
    if cfg!(target_endian = "little") {
        "LE"
    } else {
        "BE"
    }
}

fn home_dir(realm: &Realm) -> JsResult<String> {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map_err(|_| realm.type_error("home directory is not available"))
}

fn memory_info() -> (u64, u64) {
    let Ok(mut system) = sysinfo::System::new() else {
        return (0, 0);
    };
    system.refresh_memory();
    (system.total_memory(), system.free_memory())
}

fn total_memory() -> u64 {
    memory_info().0
}

fn free_memory() -> u64 {
    memory_info().1
}

fn network_interfaces(realm: &mut Realm) -> JsValue {
    let result = realm.object();
    let Ok(networks) = sysinfo::Networks::new_with_refreshed_list() else {
        return JsValue::Object(result);
    };
    for (name, data) in &networks {
        let name = name.to_string_lossy();
        let mut entries = Vec::new();
        for network in data.ip_networks() {
            let address = network.addr.to_string();
            let is_ipv4 = network.addr.is_ipv4();
            let (internal, scope_id) = match &network.addr {
                std::net::IpAddr::V4(ip) => (
                    ip.is_broadcast()
                        || ip.is_documentation()
                        || ip.is_link_local()
                        || ip.is_loopback()
                        || ip.is_multicast()
                        || ip.is_unspecified(),
                    0u32,
                ),
                std::net::IpAddr::V6(ip) => (
                    ip.is_loopback() || ip.is_multicast() || ip.is_unspecified(),
                    0u32,
                ),
            };
            let object = realm.object();
            set(&object, "address", JsValue::string(address.clone()));
            set(
                &object,
                "netmask",
                JsValue::string(if is_ipv4 {
                    prefix_to_netmask_v4(network.prefix)
                } else {
                    prefix_to_netmask_v6(network.prefix)
                }),
            );
            set(
                &object,
                "family",
                JsValue::string(if is_ipv4 { "IPv4" } else { "IPv6" }),
            );
            set(
                &object,
                "mac",
                JsValue::string(data.mac_address().to_string()),
            );
            set(&object, "internal", JsValue::Bool(internal));
            set(
                &object,
                "cidr",
                JsValue::string(format!("{address}/{}", network.prefix)),
            );
            if !is_ipv4 {
                set(&object, "scopeid", JsValue::number(scope_id as f64));
            }
            entries.push(JsValue::Object(object));
        }
        if !entries.is_empty() {
            set(
                &result,
                name.as_ref(),
                JsValue::Object(realm.array(entries)),
            );
        }
    }
    JsValue::Object(result)
}

fn prefix_to_netmask_v4(prefix: u8) -> String {
    if prefix > 32 {
        return String::new();
    }
    let prefix = prefix as u32;
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    std::net::Ipv4Addr::from(mask).to_string()
}

fn prefix_to_netmask_v6(prefix: u8) -> String {
    if prefix > 128 {
        return String::new();
    }
    let prefix = prefix as u128;
    let mask = if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - prefix)
    };
    std::net::Ipv6Addr::from(mask).to_string()
}
