//! Stage 4 checks: a worse network than loopback, simulated by Lightyear on the receiving
//! side. `--link LATENCY,JITTER,LOSS` (ms, ms, %) applies to what this process receives, so
//! 50 ms on both sides make a 100 ms round trip. Never set in a normal game.

use std::time::Duration;

use lightyear::prelude::{Link, LinkConditionerConfig, RecvLinkConditioner};

/// Puts the simulated network from the command line on a new link, if one was asked for.
pub fn condition(link: &mut Link) {
    let mut args = std::env::args().skip_while(|arg| arg != "--link").skip(1);
    let Some(text) = args.next() else {
        return;
    };
    let config = parse(&text).unwrap_or_else(|| panic!("--link expects LATENCY,JITTER,LOSS"));
    link.recv.conditioner = Some(RecvLinkConditioner::new(config));
}

fn parse(text: &str) -> Option<LinkConditionerConfig> {
    let mut numbers = text.split(',').map(|n| n.trim().parse::<f32>().ok());
    let (latency, jitter, loss) = (numbers.next()??, numbers.next()??, numbers.next()??);
    (numbers.next().is_none() && latency >= 0.0 && jitter >= 0.0 && (0.0..=100.0).contains(&loss))
        .then(|| {
            LinkConditionerConfig::default()
                .with_incoming_latency(Duration::from_micros((latency * 1000.0) as u64))
                .with_incoming_jitter(Duration::from_micros((jitter * 1000.0) as u64))
                .with_fixed_loss(loss / 100.0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_setting_is_parsed_strictly() {
        let config = parse("50, 10,2").unwrap();
        assert_eq!(config.incoming_latency, Duration::from_millis(50));
        assert_eq!(config.incoming_jitter, Duration::from_millis(10));
        assert!((config.good_loss - 0.02).abs() < 1e-6);
        for bad in ["", "50", "50,10", "50,10,2,1", "-1,0,0", "0,0,101", "a,b,c"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }
}
