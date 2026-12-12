/**
 * Async-generator reporters for Node-style test event streams.
 * @since Unreleased
 */
declare module "node:test/reporters" {
  export interface TestEvent {
    type: string;
    data: { nesting?: number; [key: string]: unknown };
  }
  export type Reporter = (source: Iterable<TestEvent> | AsyncIterable<TestEvent>) => AsyncGenerator<string>;
  export const tap: Reporter;
  export const spec: Reporter;
  export const dot: Reporter;
  export const junit: Reporter;
  export const lcov: Reporter;
  const reporters: { tap: Reporter; spec: Reporter; dot: Reporter; junit: Reporter; lcov: Reporter };
  export default reporters;
}
