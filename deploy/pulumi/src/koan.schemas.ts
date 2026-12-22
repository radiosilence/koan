import type * as pulumi from "@pulumi/pulumi";
import * as z from "zod";
import { AbsolutePath, Quantity } from "./contract.ts";
import { VERSIONS } from "./versions.ts";

const NetworkPolicyPeer = z.record(z.string(), z.unknown());

const ResourceQuantities = z.strictObject({
  cpu: Quantity,
  memory: Quantity,
});

export const KoanConfSchema = z.strictObject({
  /**
   * Fed to KOAN_GRAPHQL__ALLOWED_HOSTS and KOAN_SERVER__URL: koan
   * refuses a Host it was not told about, and share links are built on it.
   */
  hostname: z.string().min(1),
  image: z
    .strictObject({
      repository: z.string().default("ghcr.io/radiosilence/koan"),
      /** Defaults to `v${APP_VERSION}` when empty. */
      tag: z.string().default(""),
      pullPolicy: z.string().default("IfNotPresent"),
    })
    .prefault({}),
  /** Passed to the container as --port. The image already defaults to 4000. */
  api: z
    .strictObject({
      port: z.number().int().positive().default(4000),
    })
    .prefault({}),
  service: z
    .strictObject({
      /** The API Service's name. Defaults to the release's full name. */
      name: z.string().default(""),
    })
    .prefault({}),
  /** The music library, always mounted read-only. Set exactly one field. */
  library: z
    .strictObject({
      hostPath: AbsolutePath.optional(),
      existingClaim: z.string().optional(),
    })
    .refine((v) => Boolean(v.existingClaim || v.hostPath), {
      message: "library.hostPath or library.existingClaim is required",
    })
    .prefault({}),
  /**
   * koan's config, index and auth keys. Set exactly one field; leaving both
   * unset uses an emptyDir, which does not survive the pod.
   */
  state: z
    .strictObject({
      hostPath: AbsolutePath.optional(),
      existingClaim: z.string().optional(),
    })
    .prefault({}),
  initPermissions: z
    .strictObject({
      /**
       * kubelet creates a missing hostPath as root, and koan runs as uid
       * 1000, so it cannot write what root owns. Only relevant when
       * state.hostPath is set — a claim or emptyDir is already owned by the
       * pod — and skipped otherwise regardless of this flag.
       */
      enabled: z.boolean().default(true),
      image: z.string().default(VERSIONS.alpine),
    })
    .prefault({}),
  /**
   * Push notifications to koan's iOS app, which reach a phone iOS has
   * suspended, sent through kōan's push relay. On by default; `enabled:
   * false` keeps the server off the relay, and the apps ask for no
   * notifications.
   */
  push: z
    .strictObject({
      enabled: z.boolean().default(true),
    })
    .prefault({}),
  /**
   * A metamuse service in the same namespace to look artists up at: its
   * Service, and the pods and port the network policy then lets koan reach.
   * One elsewhere needs no opening, being public.
   */
  metamuse: z
    .strictObject({
      service: z.string().default("metamuse-service"),
      podLabels: z.record(z.string(), z.string()).default({ app: "metamuse" }),
      port: z.number().int().positive().default(8080),
    })
    .optional(),
  /**
   * An S3 bucket to keep pictures of artists in, so that they outlive the pod.
   * Without one they are in its cache. Its endpoint has to be a public
   * address, for the network policy lets koan reach no private one. The bucket
   * itself needs no public access. The key is kept in a Secret.
   */
  pictures: z
    .strictObject({
      endpoint: z.url(),
      region: z.string().default("auto"),
      bucket: z.string(),
      maxBytes: z.number().int().positive().optional(),
      keyId: z.custom<pulumi.Input<string>>((v) => v !== undefined && v !== ""),
      secret: z.custom<pulumi.Input<string>>((v) => v !== undefined && v !== ""),
    })
    .optional(),
  /**
   * Pin the pod to one node when state or library use a hostPath: the
   * Deployment uses the Recreate strategy, and a hostPath is only ever the
   * node's own disk.
   */
  nodeSelector: z.record(z.string(), z.string()).default({}),
  resources: z
    .strictObject({
      requests: ResourceQuantities.default({ cpu: "250m", memory: "256Mi" }),
      limits: ResourceQuantities.default({ cpu: "6", memory: "5Gi" }),
    })
    .prefault({}),
  networkPolicy: z
    .strictObject({
      /**
       * Restricts ingress to the API port and egress to DNS plus
       * the public internet (artwork, lyrics, artist-info lookups);
       * nothing inside the cluster is koan's business beyond the peers below.
       */
      enabled: z.boolean().default(true),
      api: z
        .strictObject({
          /** Defaults to a Traefik ingress controller by its pod-name label. */
          from: z.array(NetworkPolicyPeer).default([
            { podSelector: { matchLabels: { "app.kubernetes.io/name": "traefik" } } },
          ]),
        })
        .prefault({}),
      /**
       * Extra ingress rules, e.g. a node CIDR the CNI needs admitted for
       * kubelet's own readiness/liveness probes.
       */
      extraIngress: z.array(NetworkPolicyPeer).default([]),
      /**
       * Private and link-local ranges egress may not reach, even at
       * 0.0.0.0/0: everything the pod has no business talking to directly.
       */
      privateCidrs: z.array(z.string()).default([
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "169.254.0.0/16",
        "100.64.0.0/10",
      ]),
    })
    .prefault({}),
});
