// A buf plugin that writes the control API reference for the website,
// website/src/content/docs/api-reference.md, from the comments in proto/.
// `npm run generate` runs it with protoc-gen-es; `npm run check` fails when
// the page is stale.
//
// It refuses to write the page while a service, method, message, field, enum
// or enum value has no comment, so the reference grows with the API. ADR
// numbers stay in the proto comments for developers and are dropped from the
// page: the website doesn't cite ADRs.

import { create, createFileRegistry, protoInt64, ScalarType } from "@bufbuild/protobuf";
import type {
  AnyDesc,
  DescEnum,
  DescField,
  DescFile,
  DescMessage,
  DescMethod,
  DescService,
} from "@bufbuild/protobuf";
import {
  CodeGeneratorResponse_Feature,
  CodeGeneratorResponseSchema,
  FileDescriptorSetSchema,
} from "@bufbuild/protobuf/wkt";
import type { CodeGeneratorRequest, CodeGeneratorResponse } from "@bufbuild/protobuf/wkt";
import { getComments, runNodeJs } from "@bufbuild/protoplugin";

const OUT = "api-reference.md";
const SOURCE = "https://github.com/elsbrock/pinna/tree/main/proto/pinna/v1";

const problems: string[] = [];

function fileOf(desc: Exclude<AnyDesc, DescFile>): DescFile {
  switch (desc.kind) {
    case "field":
    case "oneof":
    case "rpc":
    case "enum_value":
      return desc.parent.file;
    default:
      return desc.file;
  }
}

/** `file:line` of a descriptor in its .proto file, for error messages. */
function where(desc: Exclude<AnyDesc, DescFile>): string {
  const file = fileOf(desc);
  const path = getComments(desc).sourcePath;
  const loc = file.proto.sourceCodeInfo?.location.find(
    (l: { path: number[] }) => l.path.length === path.length && l.path.every((p: number, i: number) => p === path[i]),
  );
  const line = loc ? loc.span[0] + 1 : 0;
  return `${file.proto.name}:${line}`;
}

function fullName(desc: Exclude<AnyDesc, DescFile>): string {
  switch (desc.kind) {
    case "field":
      return `${desc.parent.typeName}.${desc.name}`;
    case "enum_value":
      return `${desc.parent.typeName}.${desc.name}`;
    case "rpc":
      return `${desc.parent.typeName}.${desc.name}`;
    case "oneof":
      return `${desc.parent.typeName}.${desc.name}`;
    default:
      return desc.typeName;
  }
}

/**
 * Drops ADR citations: "(ADR 0011)", "(`[web]`, ADR 0005)". Any other
 * mention of an ADR is a problem: the sentence needs rewording.
 */
function dropAdr(text: string, desc: Exclude<AnyDesc, DescFile>): string {
  const ref = String.raw`ADRs? \d{4}(?:(?:, |,? and |,? or )(?:ADR )?\d{4})*`;
  const out = text
    .replace(new RegExp(String.raw`\s*\(${ref}\)`, "g"), "")
    .replace(new RegExp(String.raw`,\s+${ref}(?=\))`, "g"), "")
    .replace(new RegExp(String.raw`(?<=\()${ref},\s+`, "g"), "");
  if (/\bADRs?\b/.test(out)) {
    problems.push(`${where(desc)}: ${fullName(desc)} mentions an ADR outside "(ADR NNNN)"; reword it`);
  }
  return out;
}

/** The comment's lines, without the space after `//`. */
function commentLines(desc: Exclude<AnyDesc, DescFile>): string[] | undefined {
  const c = getComments(desc);
  const text = [c.leading, c.trailing].filter((t) => t !== undefined && t.trim() !== "").join("\n");
  if (text === "") return undefined;
  return dropAdr(text, desc)
    .replace(/\n+$/, "")
    .split("\n")
    .map((l) => l.replace(/^ /, "").trimEnd());
}

/** The comment as Markdown blocks, or undefined (and a problem) when it has none. */
function block(desc: Exclude<AnyDesc, DescFile>, required = true): string | undefined {
  const lines = commentLines(desc);
  if (lines === undefined) {
    if (required) problems.push(`${where(desc)}: ${desc.kind} ${fullName(desc)} has no comment`);
    return undefined;
  }
  return lines.join("\n");
}

/** The comment on one line, for a table cell. */
function cell(desc: Exclude<AnyDesc, DescFile>, fallback?: string): string {
  const lines = commentLines(desc);
  if (lines === undefined) {
    if (fallback !== undefined) return fallback;
    problems.push(`${where(desc)}: ${desc.kind} ${fullName(desc)} has no comment`);
    return "";
  }
  return lines
    .filter((l) => l !== "")
    .join(" ")
    .replace(/\s+/g, " ")
    .replace(/\|/g, "\\|");
}

/** The page's name for a type: `Status`, `Settings.Light` for a nested one. */
function shortName(desc: DescMessage | DescEnum): string {
  const pkg = desc.file.proto.package;
  return pkg && desc.typeName.startsWith(`${pkg}.`) ? desc.typeName.slice(pkg.length + 1) : desc.typeName;
}

/** The heading id the website gives `### Name`: lower case, no dots. */
function anchor(desc: DescMessage | DescEnum): string {
  return shortName(desc).toLowerCase().replace(/[^a-z0-9_-]/g, "");
}

const documented = new Set<string>();

function typeLink(desc: DescMessage | DescEnum): string {
  return documented.has(desc.typeName) ? `[\`${shortName(desc)}\`](#${anchor(desc)})` : `\`${shortName(desc)}\``;
}

function scalarName(t: ScalarType): string {
  return ScalarType[t].toLowerCase();
}

function fieldType(f: DescField): string {
  let t: string;
  switch (f.fieldKind) {
    case "scalar":
      t = `\`${scalarName(f.scalar)}\``;
      break;
    case "enum":
      t = typeLink(f.enum);
      break;
    case "message":
      t = typeLink(f.message);
      break;
    case "list":
      t = `repeated ${f.listKind === "scalar" ? `\`${scalarName(f.scalar)}\`` : typeLink(f.listKind === "enum" ? f.enum : f.message)}`;
      break;
    case "map": {
      const value = f.mapKind === "scalar" ? `\`${scalarName(f.scalar)}\`` : typeLink(f.mapKind === "enum" ? f.enum : f.message);
      t = `map from \`${scalarName(f.mapKey)}\` to ${value}`;
      break;
    }
  }
  if (f.proto.proto3Optional) t = `optional ${t}`;
  if (f.oneof) t = `${t}, one of \`${f.oneof.name}\``;
  return t;
}

function fieldTable(m: DescMessage): string {
  const rows = m.fields.map((f) => `| \`${f.name}\` | ${fieldType(f)} | ${cell(f)} |`);
  return ["| Field | Type | Description |", "| --- | --- | --- |", ...rows].join("\n");
}

function enumTable(e: DescEnum): string {
  const rows = e.values.map((v) => {
    const fallback = v.number === 0 && v.name.endsWith("_UNSPECIFIED") ? "Not set" : undefined;
    return `| \`${v.name}\` | ${cell(v, fallback)} |`;
  });
  return ["| Value | Description |", "| --- | --- |", ...rows].join("\n");
}

/**
 * A response whose only field is a message the comment adds nothing to,
 * like `Status status = 1;`, is written as one sentence instead of a table.
 */
function onlyMessageField(m: DescMessage): DescField | undefined {
  const [f] = m.fields;
  if (m.fields.length !== 1 || f.fieldKind !== "message") return undefined;
  return commentLines(f) === undefined ? f : undefined;
}

function method(rpc: DescMethod): string {
  const out: string[] = [`### ${rpc.name}`];
  const text = block(rpc);
  if (text) out.push(text);
  // A request or response that other messages use too has its own section
  // under Messages: the method links to it instead of repeating it.
  for (const m of [rpc.input, rpc.output]) {
    const extra = documented.has(m.typeName) ? undefined : block(m, false);
    if (extra) out.push(extra);
  }

  const clientStreams = rpc.methodKind === "client_streaming" || rpc.methodKind === "bidi_streaming";
  if (documented.has(rpc.input.typeName)) {
    out.push(clientStreams ? `The client streams ${typeLink(rpc.input)} messages.` : `The request is a ${typeLink(rpc.input)}.`);
  } else if (rpc.input.fields.length === 0) {
    out.push("The request is empty.");
  } else {
    out.push(clientStreams ? "The client streams requests:" : "Request:", fieldTable(rpc.input));
  }

  const streams = rpc.methodKind === "server_streaming" || rpc.methodKind === "bidi_streaming";
  const only = onlyMessageField(rpc.output);
  if (documented.has(rpc.output.typeName)) {
    out.push(streams ? `Streams ${typeLink(rpc.output)} messages.` : `Returns a ${typeLink(rpc.output)}.`);
  } else if (rpc.output.fields.length === 0) {
    out.push(streams ? "The stream's messages are empty." : "The response is empty.");
  } else if (only?.message) {
    out.push(
      streams
        ? `Streams messages with one field, \`${only.name}\`: ${typeLink(only.message)}.`
        : `Returns one field, \`${only.name}\`: ${typeLink(only.message)}.`,
    );
  } else {
    out.push(streams ? "Streams messages with these fields:" : "Response:", fieldTable(rpc.output));
  }
  return out.join("\n\n");
}

function service(s: DescService): string {
  const out = [`## ${s.name}`];
  const text = block(s);
  if (text) out.push(text);
  out.push(...s.methods.map(method));
  return out.join("\n\n");
}

function allMessages(files: DescFile[]): DescMessage[] {
  const out: DescMessage[] = [];
  const walk = (m: DescMessage) => {
    out.push(m);
    m.nestedMessages.forEach(walk);
  };
  files.forEach((f) => f.messages.forEach(walk));
  return out;
}

function allEnums(files: DescFile[]): DescEnum[] {
  return [...files.flatMap((f) => f.enums), ...allMessages(files).flatMap((m) => m.nestedEnums)];
}

function render(files: DescFile[]): string {
  const services = files.flatMap((f) => f.services);
  const messages = allMessages(files);

  // A method's request and response are described with the method, unless a
  // field uses the message too.
  const usedByField = new Set(
    messages.flatMap((m) => m.fields.flatMap((f) => (f.message ? [f.message.typeName] : []))),
  );
  const wrappers = new Set(services.flatMap((s) => s.methods.flatMap((r) => [r.input.typeName, r.output.typeName])));
  const types = messages.filter((m) => !wrappers.has(m.typeName) || usedByField.has(m.typeName));
  const enums = allEnums(files);
  for (const t of [...types, ...enums]) documented.add(t.typeName);

  const byName = (a: DescMessage | DescEnum, b: DescMessage | DescEnum) => shortName(a).localeCompare(shortName(b));
  const sections = [
    ...services.map(service),
    [
      "## Messages",
      ...types.sort(byName).flatMap((m) => {
        const out = [`### ${shortName(m)}`];
        const text = block(m);
        if (text) out.push(text);
        out.push(m.fields.length === 0 ? "It has no fields." : fieldTable(m));
        return out;
      }),
    ].join("\n\n"),
    [
      "## Enums",
      ...enums.sort(byName).flatMap((e) => {
        const out = [`### ${shortName(e)}`];
        const text = block(e);
        if (text) out.push(text);
        out.push(enumTable(e));
        return out;
      }),
    ].join("\n\n"),
  ];

  const anchors = new Map<string, string>();
  for (const t of [...types, ...enums]) {
    const other = anchors.get(anchor(t));
    if (other) problems.push(`${where(t)}: ${t.typeName} and ${other} get the same heading id on the page`);
    anchors.set(anchor(t), t.typeName);
  }

  return `---
title: Control API reference
description: Every method, message and enum of the control API, generated from its proto files.
---

<!-- Generated by dashboard/scripts/protoc-gen-docs.ts from proto/pinna/v1. Don't edit this page: change the comments in the proto files and run "npm run generate" in dashboard/. -->

> **The API can change.** Until Pinna 1.0, any release can rename, change or
> remove a method, a field or a value. The release notes say what changed.
> See [Status and roadmap](/docs/status/).

This page lists the services of the control API and their methods, then the
messages and enums they use. It is generated from the comments in
[\`proto/pinna/v1\`](${SOURCE}). To reach the API, sign in and make a call, see
[pinnactl and the control API](/docs/control-api/).

The tables give each field's name as the proto files spell it. In JSON, the
name is in lowerCamelCase: \`uptime_seconds\` is \`uptimeSeconds\`. An enum
value is its name as a string, such as \`"PHASE_IDLE"\`. A 64-bit integer,
such as \`uptime_seconds\`, is a string. A response leaves out every field that
has its default value: 0, false, an empty string or list, or an enum's first
value. So a missing \`mode\` means \`MODE_HOME_ASSISTANT\`.

A method that streams, marked "Streams" below, needs a Connect, gRPC or
gRPC-Web client. Plain HTTP and JSON work for the other methods.

${sections.join("\n\n")}
`;
}

runNodeJs({
  name: "protoc-gen-docs",
  version: "1",
  run(req: CodeGeneratorRequest): CodeGeneratorResponse {
    const registry = createFileRegistry(create(FileDescriptorSetSchema, { file: req.protoFile }));
    const files = req.fileToGenerate.map((name) => {
      const f = registry.getFile(name);
      if (!f) throw new Error(`${name} is not in the request`);
      return f;
    });
    const content = render(files);
    if (problems.length > 0) {
      throw new Error(`the API reference needs these comments first:\n${problems.join("\n")}`);
    }
    return create(CodeGeneratorResponseSchema, {
      supportedFeatures: protoInt64.parse(CodeGeneratorResponse_Feature.PROTO3_OPTIONAL),
      file: [{ name: OUT, content }],
    });
  },
});
