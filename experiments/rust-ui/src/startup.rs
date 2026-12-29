use nothing_vpn_storage::Mode;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Startup {
    pub start: bool,
    pub mode: Option<Mode>,
    pub profile: Option<String>,
}

impl Startup {
    pub fn parse(args: &[String]) -> Self {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg.trim().eq_ignore_ascii_case("--start") {
                options.start = true;
                continue;
            }
            let (key, inline) = arg
                .split_once('=')
                .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
            let mut value = || {
                inline
                    .or_else(|| args.next().map(String::as_str))
                    .unwrap_or_default()
                    .trim_matches('"')
            };
            if key.eq_ignore_ascii_case("--mode") {
                let input = value().trim();
                options.mode = [Mode::Proxy, Mode::Tun, Mode::TunApps]
                    .into_iter()
                    .find(|m| m.value().eq_ignore_ascii_case(input));
            } else if key.eq_ignore_ascii_case("--profile") {
                options.profile = Some(value().into());
            }
        }
        options
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Startup {
        Startup::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn matches_wpf_switches_quotes_and_last_value() {
        let expected = Startup {
            start: true,
            mode: Some(Mode::TunApps),
            profile: Some("abc".into()),
        };
        assert_eq!(
            parse(&[
                "--mode",
                "proxy",
                "--MODE=\"TuN_Apps\"",
                "--PROFILE",
                "abc",
                "--START"
            ]),
            expected
        );
        assert_eq!(
            parse(&[
                "--start",
                "--profile=old",
                "--profile=abc",
                "--mode",
                " tun_apps "
            ]),
            expected
        );
        assert_eq!(
            parse(&["--takeover", "--mode=tun", "--mode=unknown"]),
            Startup::default()
        );
        assert_eq!(parse(&["--mode"]), Startup::default());
        for args in [vec!["--profile"], vec!["--profile="], vec!["--profile", ""]] {
            assert_eq!(parse(&args).profile.as_deref(), Some(""));
        }
    }
}
