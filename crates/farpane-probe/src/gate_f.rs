//! Gate F: High Performance media reaches this computer although nobody has
//! allowed the probe through Windows Firewall. The recording is Gate D's, only
//! shorter. What matters is which firewall rules named this program meanwhile.

use std::fmt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::Context;

use crate::gate::Verdict;
use crate::gate_d::{Plan, Report};

const RULES: &str =
    r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";

/// An active inbound rule for one program.
#[derive(Debug, PartialEq, Eq)]
pub struct Rule {
    pub allow: bool,
    /// The IP protocol number, or none for every protocol.
    pub protocol: Option<u8>,
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.allow { "allow " } else { "block " })?;
        match self.protocol {
            Some(6) => f.write_str("TCP"),
            Some(17) => f.write_str("UDP"),
            Some(other) => write!(f, "protocol {other}"),
            None => f.write_str("everything"),
        }
    }
}

/// The inbound rules Windows has for `program` now. Reading them needs no admin
/// rights.
pub fn rules_for(program: &Path) -> anyhow::Result<Vec<Rule>> {
    let output = Command::new("reg.exe")
        .args(["query", RULES])
        .output()
        .context("reading the Windows Firewall rules")?;
    anyhow::ensure!(
        output.status.success(),
        "Windows did not list its firewall rules: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let listing = String::from_utf8_lossy(&output.stdout);
    Ok(find_rules(&listing, &program.to_string_lossy()))
}

/// Picks the active inbound rules for `program` out of `reg query`'s listing.
pub fn find_rules(listing: &str, program: &str) -> Vec<Rule> {
    let program = program.to_lowercase();
    listing
        .lines()
        .filter_map(|line| {
            let field = |name: &str| {
                line.split('|')
                    .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
            };
            let ours = field("App")?.to_lowercase() == program
                && field("Dir")? == "In"
                && field("Active")? == "TRUE";
            ours.then(|| Rule {
                allow: field("Action") == Some("Allow"),
                protocol: field("Protocol").and_then(|number| number.parse().ok()),
            })
        })
        .collect()
}

/// Long enough to show that media keeps coming.
pub fn plan() -> Plan {
    Plan {
        record: Duration::from_secs(5),
        ..Plan::default()
    }
}

pub struct Judged<'a> {
    pub report: &'a Report,
    pub before: Vec<Rule>,
    pub after: Vec<Rule>,
}

impl Judged<'_> {
    /// With a rule that allows the probe, media arriving proves nothing.
    pub fn verdict(&self) -> Verdict {
        if self.before.iter().chain(&self.after).any(|rule| rule.allow) {
            Verdict::Incomplete
        } else if self.report.recorded() {
            Verdict::Passed
        } else {
            Verdict::Failed
        }
    }
}

impl fmt::Display for Judged<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |rules: &[Rule]| match rules {
            [] => "none".to_owned(),
            rules => rules
                .iter()
                .map(Rule::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        };
        writeln!(
            f,
            "Firewall rules for this program before: {}",
            list(&self.before)
        )?;
        writeln!(
            f,
            "Firewall rules for this program after:  {}",
            list(&self.after)
        )?;
        write!(f, "{}", self.report)?;
        f.write_str(match self.verdict() {
            Verdict::Passed => "PASSED: media arrived although nothing allowed it in\n",
            Verdict::Failed => "FAILED: nothing allowed media in, and it was not recorded\n",
            Verdict::Incomplete => {
                "NOT TESTED: Windows allows this program. Copy it to a new folder and try again\n"
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As `reg query` printed them, with one rule changed to each other kind.
    const LISTING: &str = r"
HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules
    TCP Query User{2FCD7CAF}Z:\a\farpane-probe.exe    REG_SZ    v2.10|Action=Allow|Active=TRUE|Dir=In|Protocol=6|Profile=Private|Profile=Public|App=Z:\a\farpane-probe.exe|Name=farpane-probe|Desc=farpane-probe|Defer=User|
    UDP Query User{A80FE7C6}Z:\b\farpane-probe.exe    REG_SZ    v2.10|Action=Block|Active=TRUE|Dir=In|Protocol=17|Profile=Private|App=Z:\b\farpane-probe.exe|Name=farpane-probe|
    UDP Query User{A80FE7C7}Z:\b\farpane-probe.exe    REG_SZ    v2.10|Action=Allow|Active=FALSE|Dir=In|Protocol=17|App=Z:\b\farpane-probe.exe|Name=farpane-probe|
    {11111111}    REG_SZ    v2.10|Action=Allow|Active=TRUE|Dir=Out|Protocol=17|App=Z:\b\farpane-probe.exe|Name=farpane-probe|
";

    #[test]
    fn only_active_inbound_rules_of_the_same_copy_count() {
        let rule = |allow, protocol| Rule {
            allow,
            protocol: Some(protocol),
        };
        let find = |program| find_rules(LISTING, program);
        assert_eq!(find(r"z:\A\Farpane-Probe.exe"), [rule(true, 6)]);
        assert_eq!(find(r"Z:\b\farpane-probe.exe"), [rule(false, 17)]);
        assert_eq!(find(r"Z:\c\farpane-probe.exe"), []);
    }
}
