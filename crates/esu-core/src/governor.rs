//! Quyết định thu hồi RAM. Hàm thuần, không tự dừng gì: nơi gọi thực hiện.
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum State {
    Awake,
    Cool,
    Asleep,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Policy {
    pub budget: u64,
    pub cool_after: Duration,
    pub sleep_after: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            budget: 4 << 30,
            cool_after: Duration::from_secs(600),
            sleep_after: Duration::from_secs(1800),
        }
    }
}

/// Trạng thái một dự án tại thời điểm xét.
#[derive(Clone, Debug)]
pub struct Load {
    pub state: State,
    pub idle: Duration,
    /// Dự án đang hiện trên màn hình.
    pub active: bool,
    /// Đang debug, terminal đang chạy lệnh, hoặc Claude đang làm việc.
    pub busy: bool,
    pub language_servers: u64,
    pub idle_agents: u64,
    pub other: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    StopLanguageServers(usize),
    StopIdleAgents(usize),
    Sleep(usize),
}

/// Việc cần làm lúc này. Không bao giờ cho ngủ dự án đang dùng hoặc đang bận.
pub fn plan(shell: u64, loads: &[Load], policy: &Policy) -> Vec<Action> {
    let mut out = vec![];
    let mut used = shell;
    let mut rest = vec![];
    for (i, l) in loads.iter().enumerate() {
        let total = l.language_servers + l.idle_agents + l.other;
        let free = !l.active && !l.busy;
        if free && l.state != State::Asleep && l.idle >= policy.sleep_after {
            out.push(Action::Sleep(i));
        } else if free && l.state == State::Awake && l.idle >= policy.cool_after {
            out.push(Action::StopLanguageServers(i));
            used += total - l.language_servers;
            rest.push((i, 0, l.idle_agents, l.other));
        } else {
            used += total;
            if free && l.state != State::Asleep {
                rest.push((i, l.language_servers, l.idle_agents, l.other));
            }
        }
    }
    // Vượt ngân sách: lâu không dùng nhất trước, nhẹ tay trước.
    rest.sort_by_key(|r| std::cmp::Reverse(loads[r.0].idle));
    for r in &mut rest {
        if used > policy.budget && r.1 > 0 {
            used -= r.1;
            out.push(Action::StopLanguageServers(r.0));
            r.1 = 0;
        }
    }
    for r in &mut rest {
        if used > policy.budget && r.2 > 0 {
            used -= r.2;
            out.push(Action::StopIdleAgents(r.0));
            r.2 = 0;
        }
    }
    for r in &rest {
        if used > policy.budget {
            used = used.saturating_sub(r.3);
            out.push(Action::Sleep(r.0));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const MB: u64 = 1 << 20;

    fn load(idle_min: u64, ls: u64, ai: u64) -> Load {
        Load {
            state: State::Awake,
            idle: Duration::from_secs(idle_min * 60),
            active: false,
            busy: false,
            language_servers: ls * MB,
            idle_agents: ai * MB,
            other: 80 * MB,
        }
    }

    #[test]
    fn idle_projects_cool_then_sleep() {
        let l = [load(1, 900, 0), load(12, 900, 0), load(31, 900, 0)];
        assert_eq!(
            plan(0, &l, &Policy::default()),
            [Action::StopLanguageServers(1), Action::Sleep(2)]
        );
    }

    #[test]
    fn never_touches_active_or_busy() {
        let l = [
            Load { active: true, ..load(99, 9000, 0) },
            Load { busy: true, ..load(99, 9000, 0) },
        ];
        assert_eq!(plan(0, &l, &Policy::default()), []);
    }

    #[test]
    fn over_budget_reclaims_gently_and_stops_when_enough() {
        let p = Policy { budget: 2000 * MB, ..Policy::default() };
        let l = [Load { active: true, ..load(0, 900, 300) }, load(5, 700, 300), load(8, 700, 300)];
        // 3340 MB: bỏ 700 (dự án 2), 700 (dự án 1) là vừa dưới 2000.
        assert_eq!(
            plan(200 * MB, &l, &p),
            [Action::StopLanguageServers(2), Action::StopLanguageServers(1), Action::StopIdleAgents(2)]
        );
    }

    #[test]
    fn asleep_is_left_alone() {
        let l = [Load { state: State::Asleep, ..load(99, 0, 0) }];
        assert_eq!(plan(0, &l, &Policy::default()), []);
    }
}
