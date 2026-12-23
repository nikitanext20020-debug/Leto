use super::*;

// One request per identical outbound, not per display label. Different
// credentials or transport settings must always be tested separately.
pub(super) fn groups(rows: &[Row], ids: impl IntoIterator<Item = usize>) -> Vec<Vec<usize>> {
    let mut keys = std::collections::BTreeMap::new();
    let mut groups = Vec::<Vec<usize>>::new();
    for i in ids {
        let n = *keys.entry(rows[i].route_key()).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[n].push(i);
    }
    groups
}
fn primary(s: &State) -> Option<usize> {
    if s.candidates.is_empty() {
        s.actual.or(s.selected)
    } else {
        s.selected
    }
}
fn slot(i: usize, selected: Option<usize>, candidates: &[usize], auto: bool) -> Option<usize> {
    if selected == Some(i) {
        Some(if auto && !candidates.is_empty() {
            candidates.len() + 1
        } else {
            0
        })
    } else {
        candidates.iter().position(|&id| id == i).map(|pos| pos + 1)
    }
}
pub(super) fn launch(
    s: &State,
    runner: Runner,
    aliases: &[Vec<usize>],
    plan: Plan,
    wake: Wake,
) -> checks::Batch {
    let mut paths = Vec::new();
    let mut other = Vec::new();
    for (group, ids) in aliases.iter().enumerate() {
        let mapped = s.gateway.as_ref().and_then(|_| {
            ids.iter()
                .find_map(|&id| slot(id, primary(s), &s.candidates, s.opts.auto))
        });
        if let Some(n) = mapped {
            paths.push((group, n));
        } else {
            other.push((
                group,
                crate::policy::tuned(s.items[ids[0]].out.clone(), &s.opts),
            ));
        }
    }
    let active = s.gateway.clone().map(|g| (g, paths));
    let tun = s.engine.is_some() && s.opts.mode.tun();
    if let Some(active) = active {
        checks::Batch::routed(Some(active), other, runner.diagnostics(tun), plan, wake)
    } else {
        checks::Batch::all(
            other,
            runner.diagnostics(ping::leto_tun_active()),
            plan,
            wake,
        )
    }
}

pub(super) fn proxy_waves(s: &State, aliases: &[Vec<usize>], batch_size: usize) -> Vec<Vec<usize>> {
    let step = batch_size.clamp(1, 12);
    let mut active_groups = Vec::new();
    let mut other_groups = Vec::new();
    for (group, ids) in aliases.iter().enumerate() {
        let on_active = s.gateway.as_ref().is_some_and(|_| {
            ids.iter()
                .any(|&id| slot(id, primary(s), &s.candidates, s.opts.auto).is_some())
        });
        if on_active {
            active_groups.push(group);
        } else {
            other_groups.push(group);
        }
    }
    let mut waves = Vec::new();
    for part in [&active_groups, &other_groups] {
        for chunk in part.chunks(step) {
            let ids = chunk
                .iter()
                .flat_map(|&g| aliases[g].iter().copied())
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                waves.push(ids);
            }
        }
    }
    waves
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tests_share_only_identical_routes() {
        let l = profile::parse(
            "socks5://127.0.0.1:91#DE\nsocks5://127.0.0.1:92#NL\nsocks5://127.0.0.1:91#GB",
        )
        .unwrap();
        let mut rows: Vec<_> = l.items.iter().map(Row::new).collect();
        rows[2].id.push_str("-2");
        assert_eq!(groups(&rows, 0..3), [vec![0, 2], vec![1]]);
        assert_eq!(groups(&rows, [2, 1]), [vec![2], vec![1]]);
        assert_eq!(groups(&rows, [2, 0]), [vec![2, 0]]);
        assert_eq!(slot(7, Some(7), &[3, 4], true), Some(3));
        assert_eq!(slot(7, Some(7), &[3, 4], false), Some(0));
        assert_eq!(slot(4, Some(7), &[3, 4], true), Some(2));
        assert_eq!(slot(5, Some(7), &[3, 4], true), None);
    }
}
