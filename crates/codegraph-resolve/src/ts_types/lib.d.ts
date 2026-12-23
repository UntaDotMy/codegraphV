interface Object {
  toString(): string
  toLocaleString(): string
  valueOf(): Object
  /** @param key: the key. */
  hasOwnProperty(key: any): boolean
  /** @param of: the object. */
  isPrototypeOf(of: any): boolean
  /** @param key: the key. */
  propertyIsEnumerable(key: any): boolean
}
interface Function {
  /** @param self: what `this` is; @param args: the arguments. */
  apply(self: any, args?: any): any
  /** @param self: what `this` is; @param args: the arguments. */
  call(self: any, ...args: any[]): any
  /** @param self: what `this` is; @param args: the arguments. */
  bind(self: any, ...args: any[]): any
  toString(): string
}
interface String {
  /** @param at: the position. */
  charAt(at: number): string
  /** @param at: the position. */
  charCodeAt(at: number): number
  /** @param at: the position. */
  codePointAt(at: number): number
  /** @param at: the position. */
  at(at: number): string
  /** @param rest: more of them. */
  concat(...rest: string[]): string
  /** @param text: the text; @param from: where to begin. */
  indexOf(text: string, from?: number): number
  /** @param text: the text; @param from: where to begin. */
  lastIndexOf(text: string, from?: number): number
  /** @param other: what to compare with. */
  localeCompare(other: string): number
  /** @param text: the text. */
  includes(text: string): boolean
  /** @param text: the text. */
  startsWith(text: string): boolean
  /** @param text: the text. */
  endsWith(text: string): boolean
  /** @param form: which form. */
  normalize(form?: string): string
  /** @param n: how many. */
  repeat(n: number): string
  /** @param by: what to look for. */
  match(by: any): string[]
  /** @param by: what to look for. */
  matchAll(by: any): Iterable<string[]>
  /** @param by: what to look for; @param to: what to put there. */
  replace(by: any, to: any): string
  /** @param by: what to look for; @param to: what to put there. */
  replaceAll(by: any, to: any): string
  /** @param by: what to look for. */
  search(by: any): number
  /** @param from: where to begin; @param to: where to end. */
  slice(from?: number, to?: number): string
  /** @param by: what stands between the parts; @param limit: how many parts at most. */
  split(by?: any, limit?: number): string[]
  /** @param from: where to begin; @param to: where to end. */
  substring(from: number, to?: number): string
  /** @param from: where to begin; @param n: how many. */
  substr(from: number, n?: number): string
  toLowerCase(): string
  toUpperCase(): string
  trim(): string
  trimStart(): string
  trimEnd(): string
  /** @param n: how many; @param by: what to fill with. */
  padStart(n: number, by?: string): string
  /** @param n: how many; @param by: what to fill with. */
  padEnd(n: number, by?: string): string
  [at: number]: string
  length: number
}
interface Number {
  /** @param radix: the base. */
  toString(radix?: number): string
  /** @param n: how many. */
  toFixed(n?: number): string
  /** @param n: how many. */
  toPrecision(n?: number): string
  toLocaleString(): string
}
interface Boolean { valueOf(): boolean }
interface Symbol { toString(): string; description: string }
interface BigInt { toString(): string }
interface RegExp {
  /** @param text: the text. */
  exec(text: string): string[]
  /** @param text: the text. */
  test(text: string): boolean
  source: string
  flags: string
  lastIndex: number
}
interface Date { getTime(): number; toISOString(): string; toJSON(): string }
interface Error { name: string; message: string; stack?: string; cause?: any }
interface Iterator<T, R = any, N = any> {
  /** @param value: the value. */
  next(value?: N): IteratorResult<T, R>
  /** @param by: called for each element. */
  map<U>(by: (value: T, index: number) => U): Iterator<U>
  /** @param by: called for each element. */
  filter(by: (value: T, index: number) => any): Iterator<T>
  toArray(): T[]
}
interface IteratorResult<T, R = any> { done?: boolean; value: T }
interface Iterable<T, R = any, N = any> {}
interface IterableIterator<T, R = any, N = any> extends Iterator<T, R, N> {}
interface AsyncIterator<T, R = any, N = any> {
  /** @param value: the value. */
  next(value?: N): Promise<IteratorResult<T, R>>
}
interface AsyncIterable<T, R = any, N = any> {}
interface AsyncIterableIterator<T, R = any, N = any> extends AsyncIterator<T, R, N> {}
interface Generator<T = unknown, R = any, N = any> extends Iterator<T, R, N> {
  /** @param value: the value. */
  return(value: R): IteratorResult<T, R>
  /** @param e: what is thrown. */
  throw(e: any): IteratorResult<T, R>
}
interface AsyncGenerator<T = unknown, R = any, N = any> extends AsyncIterator<T, R, N> {}
interface ArrayLike<T> { length: number; [at: number]: T }
interface Array<T> {
  length: number
  [at: number]: T
  /** @param at: the position. */
  at(at: number): T
  pop(): T
  shift(): T
  /** @param items: the elements. */
  push(...items: T[]): number
  /** @param items: the elements. */
  unshift(...items: T[]): number
  /** @param items: the elements. */
  concat(...items: (T | T[])[]): T[]
  /** @param from: where to begin; @param to: where to end. */
  slice(from?: number, to?: number): T[]
  /** @param from: where to begin; @param n: how many; @param items: the elements. */
  splice(from: number, n?: number, ...items: T[]): T[]
  reverse(): T[]
  toReversed(): T[]
  /** @param by: tells which comes first. */
  sort(by?: (a: T, b: T) => number): this
  /** @param by: tells which comes first. */
  toSorted(by?: (a: T, b: T) => number): T[]
  /** @param value: the value; @param from: where to begin; @param to: where to end. */
  fill(value: T, from?: number, to?: number): this
  /** @param at: the position; @param value: the value. */
  with(at: number, value: T): T[]
  /** @param item: what to look for; @param from: where to begin. */
  indexOf(item: T, from?: number): number
  /** @param item: what to look for; @param from: where to begin. */
  lastIndexOf(item: T, from?: number): number
  /** @param item: what to look for; @param from: where to begin. */
  includes(item: T, from?: number): boolean
  /** @param by: what to put between the parts. */
  join(by?: string): string
  /** @param by: called for each element; @param self: what `this` is. */
  every(by: (value: T, index: number, array: T[]) => unknown, self?: any): boolean
  /** @param by: called for each element; @param self: what `this` is. */
  some(by: (value: T, index: number, array: T[]) => unknown, self?: any): boolean
  /** @param by: called for each element; @param self: what `this` is. */
  forEach(by: (value: T, index: number, array: T[]) => void, self?: any): void
  /** @param by: called for each element; @param self: what `this` is. */
  map<U>(by: (value: T, index: number, array: T[]) => U, self?: any): U[]
  /** @param by: called for each element; @param self: what `this` is. */
  filter<S extends T>(by: (value: T, index: number, array: T[]) => value is S, self?: any): S[]
  /** @param by: called for each element; @param self: what `this` is. */
  filter(by: (value: T, index: number, array: T[]) => unknown, self?: any): T[]
  /** @param by: called for each element; @param self: what `this` is. */
  find(by: (value: T, index: number, array: T[]) => unknown, self?: any): T
  /** @param by: called for each element; @param self: what `this` is. */
  findLast(by: (value: T, index: number, array: T[]) => unknown, self?: any): T
  /** @param by: called for each element; @param self: what `this` is. */
  findIndex(by: (value: T, index: number, array: T[]) => unknown, self?: any): number
  /** @param by: called for each element; @param self: what `this` is. */
  findLastIndex(by: (value: T, index: number, array: T[]) => unknown, self?: any): number
  /** @param by: called for each element. */
  reduce(by: (sum: T, value: T, index: number, array: T[]) => T): T
  /** @param by: called for each element; @param start: what to begin with. */
  reduce<U>(by: (sum: U, value: T, index: number, array: T[]) => U, start: U): U
  /** @param by: called for each element. */
  reduceRight(by: (sum: T, value: T, index: number, array: T[]) => T): T
  /** @param by: called for each element; @param start: what to begin with. */
  reduceRight<U>(by: (sum: U, value: T, index: number, array: T[]) => U, start: U): U
  /** @param depth: how many levels. */
  flat(depth?: number): any[]
  /** @param by: called for each element; @param self: what `this` is. */
  flatMap<U>(by: (value: T, index: number, array: T[]) => U | U[], self?: any): U[]
  keys(): IterableIterator<number>
  values(): IterableIterator<T>
  entries(): IterableIterator<[number, T]>
}
interface ReadonlyArray<T> extends Array<T> {}
interface Map<K, V> {
  size: number
  /** @param key: the key. */
  get(key: K): V
  /** @param key: the key. */
  has(key: K): boolean
  /** @param key: the key; @param value: the value. */
  set(key: K, value: V): this
  /** @param key: the key. */
  delete(key: K): boolean
  clear(): void
  /** @param by: called for each element; @param self: what `this` is. */
  forEach(by: (value: V, key: K, map: Map<K, V>) => void, self?: any): void
  keys(): IterableIterator<K>
  values(): IterableIterator<V>
  entries(): IterableIterator<[K, V]>
}
interface ReadonlyMap<K, V> extends Map<K, V> {}
interface WeakMap<K, V> {
  /** @param key: the key. */
  get(key: K): V
  /** @param key: the key. */
  has(key: K): boolean
  /** @param key: the key; @param value: the value. */
  set(key: K, value: V): this
  /** @param key: the key. */
  delete(key: K): boolean
}
interface Set<T> {
  size: number
  /** @param value: the value. */
  add(value: T): this
  /** @param value: the value. */
  has(value: T): boolean
  /** @param value: the value. */
  delete(value: T): boolean
  clear(): void
  /** @param by: called for each element; @param self: what `this` is. */
  forEach(by: (value: T, key: T, set: Set<T>) => void, self?: any): void
  keys(): IterableIterator<T>
  values(): IterableIterator<T>
  entries(): IterableIterator<[T, T]>
}
interface ReadonlySet<T> extends Set<T> {}
interface WeakSet<T> {
  /** @param value: the value. */
  add(value: T): this
  /** @param value: the value. */
  has(value: T): boolean
  /** @param value: the value. */
  delete(value: T): boolean
}
interface WeakRef<T> { deref(): T }
interface PromiseLike<T> {
  /** @param done: called with what it gives; @param failed: called with why it failed; @param reason: why it failed. */
  then<A = T, B = never>(done?: (value: T) => A | PromiseLike<A>, failed?: (reason: any) => B | PromiseLike<B>): PromiseLike<A | B>
}
interface Promise<T> {
  /** @param done: called with what it gives; @param failed: called with why it failed; @param reason: why it failed. */
  then<A = T, B = never>(done?: (value: T) => A | PromiseLike<A>, failed?: (reason: any) => B | PromiseLike<B>): Promise<A | B>
  /** @param failed: called with why it failed. */
  catch<B = never>(failed?: (reason: any) => B | PromiseLike<B>): Promise<T | B>
  /** @param done: called with what it gives. */
  finally(done?: () => void): Promise<T>
}
interface Record<K, V> { [key: string]: V }
interface ThisType<T> {}
type Partial<T> = T
type Required<T> = T
type Readonly<T> = T
type NonNullable<T> = T
type NoInfer<T> = T
type Pick<T, K> = T
type Omit<T, K> = T
type Exclude<T, U> = T
type Extract<T, U> = T
interface ObjectConstructor {
  /** @param o: the object. */
  keys(o: any): string[]
  /** @param o: the object. */
  values<T>(o: { [key: string]: T }): T[]
  /** @param o: the object. */
  entries<T>(o: { [key: string]: T }): [string, T][]
  /** @param to: the object that gets them; @param from: the object they come from; @param rest: more of them. */
  assign<T, U>(to: T, from: U, ...rest: any[]): T & U
  /** @param o: the object. */
  freeze<T>(o: T): T
  /** @param o: the object. */
  seal<T>(o: T): T
  /** @param o: the object; @param by: its properties. */
  create(o: any, by?: any): any
  /** @param of: what it is made of. */
  fromEntries<T>(of: Iterable<[any, T]>): { [key: string]: T }
  /** @param a: a value; @param b: another. */
  is(a: any, b: any): boolean
  /** @param o: the object. */
  getOwnPropertyNames(o: any): string[]
  /** @param o: the object. */
  getPrototypeOf(o: any): any
  /** @param o: the object; @param to: what it gets. */
  setPrototypeOf<T>(o: T, to: any): T
  /** @param o: the object; @param key: the key; @param by: what it is. */
  defineProperty<T>(o: T, key: any, by: any): T
  /** @param o: the object; @param key: the key. */
  hasOwn(o: any, key: any): boolean
}
declare var Object: ObjectConstructor
interface ArrayConstructor {
  /** @param items: the elements. */
  new <T>(...items: T[]): T[]
  /** @param of: what it is made of. */
  from<T>(of: Iterable<T> | ArrayLike<T>): T[]
  /** @param of: what it is made of; @param by: called for each element; @param value: the value; @param index: its position. */
  from<T, U>(of: Iterable<T> | ArrayLike<T>, by: (value: T, index: number) => U): U[]
  /** @param items: the elements. */
  of<T>(...items: T[]): T[]
  /** @param x: the value. */
  isArray(x: any): x is any[]
}
declare var Array: ArrayConstructor
interface PromiseConstructor {
  /** @param run: given the two ways to end; @param reason: why it failed. */
  new <T>(run: (done: (value: T | PromiseLike<T>) => void, failed: (reason?: any) => void) => void): Promise<T>
  /** @param value: the value. */
  resolve<T>(value?: T | PromiseLike<T>): Promise<T>
  /** @param reason: why it failed. */
  reject<T = never>(reason?: any): Promise<T>
  /** @param of: what it is made of. */
  all<T>(of: Iterable<T | PromiseLike<T>>): Promise<T[]>
  /** @param of: what it is made of. */
  race<T>(of: Iterable<T | PromiseLike<T>>): Promise<T>
  /** @param of: what it is made of. */
  any<T>(of: Iterable<T | PromiseLike<T>>): Promise<T>
}
declare var Promise: PromiseConstructor
interface MapConstructor {
  /** @param of: what it is made of. */
  new <K = any, V = any>(of?: Iterable<[K, V]> | null): Map<K, V>
}
declare var Map: MapConstructor
interface WeakMapConstructor {
  /** @param of: what it is made of. */
  new <K = any, V = any>(of?: Iterable<[K, V]> | null): WeakMap<K, V>
}
declare var WeakMap: WeakMapConstructor
interface SetConstructor {
  /** @param of: what it is made of. */
  new <T = any>(of?: Iterable<T> | null): Set<T>
}
declare var Set: SetConstructor
interface WeakSetConstructor {
  /** @param of: what it is made of. */
  new <T = any>(of?: Iterable<T> | null): WeakSet<T>
}
declare var WeakSet: WeakSetConstructor
interface WeakRefConstructor {
  /** @param of: what it is made of. */
  new <T>(of: T): WeakRef<T>
}
declare var WeakRef: WeakRefConstructor
interface ErrorConstructor {
  /** @param message: what it says; @param by: what it is made of. */
  new (message?: string, by?: any): Error
  /** @param message: what it says. */
  (message?: string): Error
  /** @param o: the object; @param by: where the stack begins. */
  captureStackTrace(o: any, by?: any): void
}
declare var Error: ErrorConstructor
declare var TypeError: ErrorConstructor
declare var RangeError: ErrorConstructor
declare var SyntaxError: ErrorConstructor
interface DateConstructor {
  /** @param by: what it is made of. */
  new (...by: any[]): Date
  now(): number
  /** @param text: the text. */
  parse(text: string): number
  /** @param by: the parts of a date. */
  UTC(...by: number[]): number
}
declare var Date: DateConstructor
interface RegExpConstructor {
  /** @param text: the text; @param flags: how to look. */
  new (text: any, flags?: string): RegExp
  /** @param text: the text; @param flags: how to look. */
  (text: any, flags?: string): RegExp
}
declare var RegExp: RegExpConstructor
interface StringConstructor {
  /** @param x: the value. */
  (x?: any): string
  /** @param by: the codes. */
  fromCharCode(...by: number[]): string
  /** @param by: the parts. */
  raw(...by: any[]): string
}
declare var String: StringConstructor
interface NumberConstructor {
  /** @param x: the value. */
  (x?: any): number
  /** @param x: the value. */
  isInteger(x: any): boolean
  /** @param x: the value. */
  isFinite(x: any): boolean
  /** @param x: the value. */
  isNaN(x: any): boolean
  /** @param x: the value; @param by: the base. */
  parseInt(x: string, by?: number): number
  /** @param x: the value. */
  parseFloat(x: string): number
}
declare var Number: NumberConstructor
interface BooleanConstructor {
  /** @param x: the value. */
  (x?: any): boolean
}
declare var Boolean: BooleanConstructor
interface JSON {
  /** @param text: the text; @param by: called for each value. */
  parse(text: string, by?: any): any
  /** @param x: the value; @param by: called for each value; @param space: what lines begin with. */
  stringify(x: any, by?: any, space?: any): string
}
declare var JSON: JSON
interface Math {
  /** @param by: called for each element. */
  [key: string]: (...by: number[]) => number
}
declare var Math: Math
interface Console {
  /** @param by: called for each element. */
  [key: string]: (...by: any[]) => void
}
declare var console: Console
