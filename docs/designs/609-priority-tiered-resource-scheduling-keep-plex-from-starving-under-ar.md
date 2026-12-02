# Design: optional priority tiers for scheduling and eviction

Issue: [#609](https://github.com/phaedrus1992/servarr-operator/issues/609) · v1.5.0

## Scope correction

Kubernetes PriorityClass affects scheduler ordering and contributes to eviction ordering. It does not reserve CPU cycles, limit disk I/O, or guarantee that Plex cannot starve. This feature provides that bounded scheduling benefit; CPU requests, storage capacity, and placement remain separate controls. The previous draft's eviction guarantee was too strong. Kubernetes eviction also considers usage relative to requests and other factors; tests must not assert a universal ordering across unlike workloads.

## Configuration

Add optional `spec.priorityTier` with enum `low|medium|high`. Omission resolves by AppType only when the chart's new `priorityClasses.enabled` is true (default false for upgrade compatibility). Define default classification exhaustively: Plex and Jellyfin high; Sonarr, Radarr, Lidarr, Prowlarr, Jackett, Seerr, Bazarr, Tautulli and Maintainerr medium; Sabnzbd, Transmission, Unpackerr, Cleanuparr, Houndarr and Subgen low; SshBastion medium. New app variants must explicitly choose a priority classification. Do not reuse `AppType::tier()`: that numeric tier represents deployment ordering, not workload scheduling priority.

Pass priorityTier unchanged through MediaStack's per-app expansion. If classes are disabled and the CR sets priorityTier, reject via admission when configured to know this capability, and report `PriorityClassUnavailable` during reconcile; never silently promise applied priority. Render no priorityClassName for omitted tier while disabled.

## Cluster resource ownership

Create three cluster-scoped PriorityClasses in the operator Helm chart, named `<release-name>-servarr-low`, `...-medium`, and `...-high`, with values 1000, 2000, 3000, `globalDefault: false`, and `preemptionPolicy: Never`. Supply resolved class names to the operator through chart configuration so multiple installations do not compete. Helm owns the classes; a namespaced ServarrApp must not be their ownerReference. Do not grant the operator cluster-scoped write permission merely to create them.

The operator may GET the selected class and must surface NotFound/Forbidden without applying a pod template that claims success. Existing class name collisions cause install failure rather than adoption. Do not delete/recreate classes to change immutable settings. Document uninstall and migration behavior: existing pods retain their assigned priority, while future pods referring to removed classes fail admission. Remove references before removing classes.

## Rendering and placement

Set only `pod.spec.priorityClassName`. Preserve explicit resources, GPU/node affinity, NFS locality, selectors and tolerations. No descheduler, automatic preemption, resource resizing, or added hard anti-affinity is part of this design. Provide operational guidance on requests and optional existing placement controls, and explicitly describe the limits on a single-node cluster.

## Acceptance

Test all AppTypes, explicit overrides, disabled mode, MediaStack propagation, class-name collision and missing class status. Render chart fixtures to verify nonpreempting, non-global classes with no namespaced ownerReference. In a cluster, confirm queued higher-priority pods are preferred under controlled equal-resource conditions and cannot preempt running low-priority pods. Verify that enabling the feature changes pod templates and therefore can roll workloads; document the rollout before users enable it.

Reference: [Kubernetes pod priority](https://kubernetes.io/docs/concepts/scheduling-eviction/pod-priority-preemption/).
