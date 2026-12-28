//! Whether Windows' own firewall blocks the phone remote (W235).
//!
//! Windows asks about `videorc-backend.exe` the first time Phone remote
//! listens, and writes Block rules for it: on Cancel, on No, and whatever
//! someone without administrator rights presses. They stay until they are
//! changed or deleted, and a Block rule wins over an Allow rule. Our own bind
//! still succeeds, so without reading the rules Settings only knew
//! "Listening".
//!
//! Only a block that Windows' rules prove is ever claimed. That a phone does
//! get through can't be known here (the router, another firewall, a rule from
//! an administrator), so a `false` means "nothing found", never "open".
#![cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]

/// Any protocol, and TCP, as `INetFwRule::Protocol` numbers them.
const PROTOCOL_ANY: i32 = 256;
const PROTOCOL_TCP: i32 = 6;

/// An enabled inbound Block rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRule {
    /// The program's full path; empty for a rule about every program.
    pub program: String,
    /// Set when the rule is about one Windows service only.
    pub service: String,
    pub protocol: i32,
    /// "*", or ports and ranges with commas; empty reads as any.
    pub local_ports: String,
    /// The phone's port, which it picks at random.
    pub remote_ports: String,
    pub local_addresses: String,
    pub remote_addresses: String,
    /// "All", or some of Wireless, Lan and RemoteAccess.
    pub interface_types: String,
    /// Only for some adapters by name, some users, computers or a Store app.
    pub narrowed: bool,
    /// The network types it is for: Domain 1, Private 2, Public 4.
    pub networks: i32,
}

/// What Windows says about its firewall right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsFirewall {
    /// The network types this computer is connected to.
    pub networks_in_use: i32,
    /// The network types the firewall is switched on for, on every adapter.
    pub networks_guarded: i32,
    /// False when an administrator's policy replaces this computer's rules.
    pub own_rules_count: bool,
    pub block_rules: Vec<BlockRule>,
}

impl WindowsFirewall {
    /// Whether these rules stop every phone from reaching `program` on `port`.
    pub fn blocks(&self, program: &str, port: u16) -> bool {
        if !self.own_rules_count || self.networks_in_use == 0 {
            return false;
        }
        let blocked = self
            .block_rules
            .iter()
            .filter(|rule| rule.stops(program, port))
            .fold(0, |networks, rule| networks | rule.networks);
        // Another network this computer is on may still let a phone in.
        self.networks_in_use & self.networks_guarded & blocked == self.networks_in_use
    }
}

impl BlockRule {
    fn stops(&self, program: &str, port: u16) -> bool {
        same_program(&self.program, program)
            && self.service.is_empty()
            && !self.narrowed
            && matches!(self.protocol, PROTOCOL_ANY | PROTOCOL_TCP)
            && ports_include(&self.local_ports, port)
            && is_any(&self.remote_ports)
            && is_any(&self.local_addresses)
            && is_any(&self.remote_addresses)
            && (self.interface_types.is_empty() || self.interface_types.eq_ignore_ascii_case("all"))
    }
}

fn is_any(value: &str) -> bool {
    matches!(value.trim(), "" | "*")
}

fn ports_include(ports: &str, port: u16) -> bool {
    is_any(ports)
        || ports.split(',').any(|part| {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            match (first.trim().parse::<u16>(), last.trim().parse::<u16>()) {
                (Ok(first), Ok(last)) => (first..=last).contains(&port),
                _ => false,
            }
        })
}

/// Windows' paths ignore case, and Windows writes them in small letters. The
/// rule's name is no help: "Videorc" once, "videorc-backend.exe" another time.
fn same_program(rule: &str, program: &str) -> bool {
    let plain = |path: &str| {
        path.trim()
            .trim_start_matches(r"\\?\")
            .replace('/', r"\")
            .to_lowercase()
    };
    !rule.trim().is_empty() && plain(rule) == plain(program)
}

/// Whether Windows' firewall blocks this program on `port`. It reads a few
/// hundred rules, so never call it on an async worker. Anything that can't be
/// read counts as nothing found.
#[cfg(target_os = "windows")]
pub fn blocks_this_program(port: u16) -> bool {
    let Ok(program) = std::env::current_exe() else {
        return false;
    };
    match windows_rules::read() {
        Ok(firewall) => firewall.blocks(&program.to_string_lossy(), port),
        Err(error) => {
            tracing::debug!("Windows' firewall rules can't be read: {error}");
            false
        }
    }
}

/// macOS and Linux have no such rule to read.
#[cfg(not(target_os = "windows"))]
pub fn blocks_this_program(_port: u16) -> bool {
    false
}

#[cfg(target_os = "windows")]
mod windows_rules {
    use windows::Win32::Foundation::VARIANT_TRUE;
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, INetFwRule, INetFwRule3, NET_FW_ACTION_BLOCK,
        NET_FW_MODIFY_STATE_GP_OVERRIDE, NET_FW_PROFILE_TYPE2, NET_FW_PROFILE2_DOMAIN,
        NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC, NET_FW_RULE_DIR_IN, NetFwPolicy2,
    };
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::System::Ole::IEnumVARIANT;
    use windows::Win32::System::Variant::{VARIANT, VT_DISPATCH, VT_UNKNOWN};
    use windows::core::{BSTR, Interface, Result};

    use super::{BlockRule, PROTOCOL_ANY, WindowsFirewall};

    /// Windows' rules as they are now. Reading needs no administrator rights.
    /// COM is ready on every thread (`windows_com_lifetime`).
    pub fn read() -> Result<WindowsFirewall> {
        // SAFETY: plain COM calls on interfaces this function owns.
        unsafe {
            let policy: INetFwPolicy2 =
                CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
            let mut networks_guarded = 0;
            for network in [
                NET_FW_PROFILE2_DOMAIN,
                NET_FW_PROFILE2_PRIVATE,
                NET_FW_PROFILE2_PUBLIC,
            ] {
                if guarded(&policy, network)? {
                    networks_guarded |= network.0;
                }
            }
            Ok(WindowsFirewall {
                networks_in_use: policy.CurrentProfileTypes()?,
                networks_guarded,
                own_rules_count: policy.LocalPolicyModifyState()?
                    != NET_FW_MODIFY_STATE_GP_OVERRIDE,
                block_rules: block_rules(&policy)?,
            })
        }
    }

    unsafe fn guarded(policy: &INetFwPolicy2, network: NET_FW_PROFILE_TYPE2) -> Result<bool> {
        // An adapter can be left out of the firewall that is on.
        unsafe {
            Ok(policy.get_FirewallEnabled(network)? == VARIANT_TRUE
                && policy.get_ExcludedInterfaces(network)?.is_empty())
        }
    }

    unsafe fn block_rules(policy: &INetFwPolicy2) -> Result<Vec<BlockRule>> {
        unsafe {
            let all: IEnumVARIANT = policy.Rules()?._NewEnum()?.cast()?;
            let mut found = Vec::new();
            loop {
                let mut item = [VARIANT::default()];
                let mut fetched = 0;
                all.Next(&mut item, &mut fetched).ok()?;
                if fetched == 0 {
                    return Ok(found);
                }
                // One odd rule never hides the others.
                if let Some(rule) = rule_of(&item[0])
                    && let Ok(Some(rule)) = block_rule(&rule)
                {
                    found.push(rule);
                }
            }
        }
    }

    unsafe fn rule_of(item: &VARIANT) -> Option<INetFwRule> {
        // SAFETY: the tag says which member of the union is set.
        unsafe {
            let value = &item.Anonymous.Anonymous;
            match value.vt {
                VT_DISPATCH => value.Anonymous.pdispVal.as_ref()?.cast().ok(),
                VT_UNKNOWN => value.Anonymous.punkVal.as_ref()?.cast().ok(),
                _ => None,
            }
        }
    }

    /// Whether the rule names users, computers or a Store app.
    unsafe fn for_some_only(rule: &INetFwRule) -> Result<bool> {
        unsafe {
            let rule: INetFwRule3 = rule.cast()?;
            Ok(!(rule.LocalUserOwner()?.is_empty()
                && rule.LocalUserAuthorizedList()?.is_empty()
                && rule.RemoteUserAuthorizedList()?.is_empty()
                && rule.RemoteMachineAuthorizedList()?.is_empty()
                && rule.LocalAppPackageId()?.is_empty()))
        }
    }

    /// `None` for a rule that is off, outbound or allows.
    unsafe fn block_rule(rule: &INetFwRule) -> Result<Option<BlockRule>> {
        unsafe {
            if rule.Action()? != NET_FW_ACTION_BLOCK
                || rule.Direction()? != NET_FW_RULE_DIR_IN
                || rule.Enabled()? != VARIANT_TRUE
            {
                return Ok(None);
            }
            // What can't be read may narrow the rule, so an error skips it. A
            // rule for any protocol has no ports to read.
            let protocol = rule.Protocol()?;
            let (local_ports, remote_ports) = if protocol == PROTOCOL_ANY {
                (BSTR::new(), BSTR::new())
            } else {
                (rule.LocalPorts()?, rule.RemotePorts()?)
            };
            Ok(Some(BlockRule {
                program: rule.ApplicationName()?.to_string(),
                service: rule.ServiceName()?.to_string(),
                protocol,
                local_ports: local_ports.to_string(),
                remote_ports: remote_ports.to_string(),
                local_addresses: rule.LocalAddresses()?.to_string(),
                remote_addresses: rule.RemoteAddresses()?.to_string(),
                interface_types: rule.InterfaceTypes()?.to_string(),
                narrowed: !rule.Interfaces()?.is_empty() || for_some_only(rule)?,
                networks: rule.Profiles()?,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOMAIN: i32 = 1;
    const PRIVATE: i32 = 2;
    const PUBLIC: i32 = 4;
    const ENGINE: &str = r"C:\Program Files\Videorc\videorc-backend.exe";
    const PORT: u16 = 7420;

    /// The rule Windows writes on Cancel, as the Windows PC showed it.
    fn cancelled(protocol: i32) -> BlockRule {
        BlockRule {
            program: ENGINE.into(),
            service: String::new(),
            protocol,
            local_ports: "*".into(),
            remote_ports: "*".into(),
            local_addresses: "*".into(),
            remote_addresses: "*".into(),
            interface_types: "All".into(),
            narrowed: false,
            networks: PUBLIC,
        }
    }

    fn after_cancel() -> WindowsFirewall {
        WindowsFirewall {
            networks_in_use: PUBLIC,
            networks_guarded: DOMAIN | PRIVATE | PUBLIC,
            own_rules_count: true,
            // One for TCP, one for UDP.
            block_rules: vec![cancelled(PROTOCOL_TCP), cancelled(17)],
        }
    }

    #[test]
    fn cancel_in_windows_question_reads_as_blocked() {
        assert!(after_cancel().blocks(ENGINE, PORT));
        assert!(after_cancel().blocks(r"c:\program files\videorc\VIDEORC-backend.exe", PORT));
    }

    #[test]
    fn nothing_is_claimed_that_the_rules_dont_prove() {
        let with = |change: fn(&mut WindowsFirewall)| {
            let mut firewall = after_cancel();
            change(&mut firewall);
            firewall.blocks(ENGINE, PORT)
        };
        assert!(!with(|f| f.block_rules.clear()), "no rule");
        assert!(!with(|f| f.networks_guarded = PRIVATE), "firewall off here");
        assert!(!with(|f| f.networks_in_use = PRIVATE), "another network");
        assert!(!with(|f| f.networks_in_use = 0), "no network");
        assert!(
            !with(|f| f.networks_in_use = PRIVATE | PUBLIC),
            "a phone may come in over the private network"
        );
        assert!(!with(|f| f.own_rules_count = false), "a policy decides");
        assert!(!with(|f| f.block_rules.retain(|r| r.protocol == 17)), "UDP");
        assert!(
            !with(|f| f.block_rules[0].program = r"C:\Other\videorc-backend.exe".into()),
            "another copy of Videorc"
        );
        assert!(!with(|f| f.block_rules[0].program.clear()), "no program");
        assert!(!with(|f| f.block_rules[0].service = "Spooler".into()));
        assert!(!with(
            |f| f.block_rules[0].remote_addresses = "10.0.0.9/32".into()
        ));
        assert!(!with(
            |f| f.block_rules[0].local_addresses = "10.0.0.9".into()
        ));
        assert!(!with(|f| f.block_rules[0].interface_types = "Lan".into()));
        assert!(!with(|f| f.block_rules[0].remote_ports = "80".into()));
        assert!(!with(|f| f.block_rules[0].narrowed = true), "for some only");
        assert!(!with(
            |f| f.block_rules[0].local_ports = "80,8000-8100".into()
        ));
    }

    #[test]
    fn rules_for_every_network_and_for_our_port_count() {
        let mut firewall = after_cancel();
        firewall.networks_in_use = PRIVATE | PUBLIC;
        firewall.block_rules[0].networks = i32::MAX;
        firewall.block_rules[0].protocol = PROTOCOL_ANY;
        firewall.block_rules[0].local_ports = "80, 7420-7429".into();
        assert!(firewall.blocks(ENGINE, PORT));
        // Two rules, one network each.
        firewall.block_rules = vec![cancelled(PROTOCOL_TCP), cancelled(PROTOCOL_TCP)];
        firewall.block_rules[1].networks = PRIVATE;
        assert!(firewall.blocks(ENGINE, PORT));
    }

    /// The real rules of the machine the test runs on, read only.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_rules_can_be_read() {
        crate::windows_com_lifetime::install();
        let firewall = std::thread::spawn(windows_rules::read)
            .join()
            .unwrap()
            .expect("Windows' firewall rules");
        assert_eq!(firewall.networks_guarded & !(DOMAIN | PRIVATE | PUBLIC), 0);
        assert!(!firewall.blocks(r"C:\no\such\program.exe", PORT));
    }
}
