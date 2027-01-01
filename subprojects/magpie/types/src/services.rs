/* src/services.rs
 *
 * Copyright 2025 Mission Center Developers
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

include!(concat!(env!("OUT_DIR"), "/magpie.services.rs"));

impl ServiceActionTarget {
    /// A manager-qualified identity check using the exact cache that resolves the command.
    pub fn matches(
        &self,
        id: u64,
        user: &std::collections::HashMap<u64, Service>,
        system: &std::collections::HashMap<u64, Service>,
    ) -> bool {
        let (expected, other) = if self.user {
            (user, system)
        } else {
            (system, user)
        };
        !other.contains_key(&id)
            && expected.get(&id).is_some_and(|service| {
                service.id == id
                    && service.name == self.name
                    && service.running == self.running
                    && service.pid.filter(|&pid| pid != 0) == self.pid
            })
    }
}

#[cfg(test)]
mod guarded_action_tests {
    use super::*;
    use prost::Message;

    #[derive(Clone, PartialEq, Message)]
    struct LegacyRequest {
        #[prost(oneof = "LegacyAction", tags = "5, 6")]
        action: Option<LegacyAction>,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    enum LegacyAction {
        #[prost(message, tag = "5")]
        Stop(RequestServiceStop),
        #[prost(message, tag = "6")]
        Restart(RequestServiceRestart),
    }

    #[test]
    fn guarded_action_never_decodes_as_legacy_stop_or_restart() {
        for restart in [false, true] {
            let guarded = ServicesRequest {
                request: Some(services_request::Request::GuardedServiceAction(
                    RequestGuardedServiceAction {
                        service_id: 17,
                        expected: Some(ServiceActionTarget {
                            name: "test.service".into(),
                            user: true,
                            running: true,
                            pid: Some(73),
                        }),
                        restart,
                    },
                )),
            };
            let encoded = guarded.encode_to_vec();
            assert!(LegacyRequest::decode(encoded.as_slice())
                .unwrap()
                .action
                .is_none());
            assert_eq!(
                ServicesRequest::decode(encoded.as_slice()).unwrap(),
                guarded
            );
        }
    }
}
