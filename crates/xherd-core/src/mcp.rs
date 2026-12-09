//! MCP tool names a saved agent or repository profile pre-approves
//! (`mcpTools`, issue #292, R2). Pure.

pub const MAX_TOOLS: usize = 100;

/// Check a list of exact `mcp__<server>__<tool>` names: server and tool are
/// letters, digits, `-` and `_` (the first `__` after the prefix splits them),
/// at most [`MAX_TOOLS`] names. No wildcard, no whole-server entry, no
/// non-MCP tool. The message names the bad entry.
pub fn check_tools(tools: &[String]) -> Result<(), String> {
    if tools.len() > MAX_TOOLS {
        return Err(format!(
            "mcpTools: {} names, at most {MAX_TOOLS}",
            tools.len()
        ));
    }
    for name in tools {
        if !valid(name) {
            return Err(format!(
                "mcpTools {name:?}: an exact mcp__<server>__<tool> name is needed \
                 (letters, digits, - and _ only)"
            ));
        }
    }
    Ok(())
}

fn valid(name: &str) -> bool {
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    let Some(rest) = name.strip_prefix("mcp__") else {
        return false;
    };
    let Some((server, tool)) = rest.split_once("__") else {
        return false;
    };
    plain(server) && plain(tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn exact_names_pass() {
        assert!(check_tools(&v(&["mcp__canva__export-design", "mcp__a_b__c_d"])).is_ok());
        assert!(check_tools(&[]).is_ok());
    }

    #[test]
    fn a_wildcard_is_refused() {
        let e = check_tools(&v(&["mcp__canva__*"])).unwrap_err();
        assert!(e.contains("mcp__canva__*"), "{e}");
    }

    #[test]
    fn a_non_mcp_tool_is_refused() {
        let e = check_tools(&v(&["Bash(ls)"])).unwrap_err();
        assert!(e.contains("Bash(ls)"), "{e}");
        assert!(check_tools(&v(&["Write"])).is_err());
    }

    #[test]
    fn an_empty_server_or_tool_is_refused() {
        assert!(check_tools(&v(&["mcp____tool"])).is_err());
        assert!(check_tools(&v(&["mcp__server__"])).is_err());
        assert!(check_tools(&v(&["mcp__server"])).is_err());
        assert!(check_tools(&v(&["mcp__"])).is_err());
    }

    #[test]
    fn a_whole_server_entry_is_refused() {
        assert!(check_tools(&v(&["mcp__canva"])).is_err());
    }

    #[test]
    fn the_message_names_the_bad_entry_among_good_ones() {
        let e = check_tools(&v(&["mcp__a__b", "mcp__c d__e"])).unwrap_err();
        assert!(e.contains("mcp__c d__e"), "{e}");
    }

    #[test]
    fn up_to_100_names_pass_and_101_do_not() {
        let ok: Vec<String> = (0..100).map(|i| format!("mcp__s__t{i}")).collect();
        assert!(check_tools(&ok).is_ok());
        let too_many: Vec<String> = (0..101).map(|i| format!("mcp__s__t{i}")).collect();
        let e = check_tools(&too_many).unwrap_err();
        assert!(e.contains("101"), "{e}");
    }
}
