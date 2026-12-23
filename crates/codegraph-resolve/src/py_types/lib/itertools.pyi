from typing import *

_T = TypeVar("_T")
_S = TypeVar("_S")

class chain(Iterator[_T]):
    # @param iterables: the values.
    def __new__(cls, *iterables: Iterable[_T]) -> Self: ...
    @classmethod
    # @param iterable: the values.
    def from_iterable(cls, iterable: Iterable[Iterable[_S]], /) -> chain[_S]: ...

class count(Iterator[int]): ...

class cycle(Iterator[_T]):
    # @param iterable: the values.
    def __new__(cls, iterable: Iterable[_T], /) -> Self: ...

class repeat(Iterator[_T]):
    # @param object: the object; @param times: how often.
    def __new__(cls, object: _T, times: int = ...) -> Self: ...

class islice(Iterator[_T]):
    # @param iterable: the values; @param start: where it starts; @param stop: where it ends; @param step: how far apart.
    def __new__(cls, iterable: Iterable[_T], start: Any, stop: Any = None, step: Any = None, /) -> Self: ...

class takewhile(Iterator[_T]):
    # @param predicate: the test; @param iterable: the values.
    def __new__(cls, predicate: Callable[[_T], Any], iterable: Iterable[_T], /) -> Self: ...

class dropwhile(Iterator[_T]):
    # @param predicate: the test; @param iterable: the values.
    def __new__(cls, predicate: Callable[[_T], Any], iterable: Iterable[_T], /) -> Self: ...

class filterfalse(Iterator[_T]):
    # @param function: the function; @param iterable: the values.
    def __new__(cls, function: Callable[[_T], Any] | None, iterable: Iterable[_T], /) -> Self: ...

class groupby(Iterator[tuple[_S, Iterator[_T]]], Generic[_S, _T]):
    @overload
    # @param iterable: the values; @param key: the key.
    def __new__(cls, iterable: Iterable[_T], key: None = None) -> groupby[_T, _T]: ...
    @overload
    # @param iterable: the values; @param key: the key.
    def __new__(cls, iterable: Iterable[_T], key: Callable[[_T], _S]) -> groupby[_S, _T]: ...

# @param iterable: the values.
def pairwise(iterable: Iterable[_T], /) -> Iterator[tuple[_T, _T]]: ...
# @param iterable: the values; @param r: how many of them.
def combinations(iterable: Iterable[_T], r: int) -> Iterator[tuple[_T, ...]]: ...
# @param iterable: the values; @param r: how many of them.
def permutations(iterable: Iterable[_T], r: int | None = None) -> Iterator[tuple[_T, ...]]: ...

@overload
# @param iter1: values 1; @param repeat: how often.
def product(iter1: Iterable[_T], /, *, repeat: int = 1) -> Iterator[tuple[_T, ...]]: ...
@overload
# @param iter1: values 1; @param iter2: values 2.
def product(iter1: Iterable[_T], iter2: Iterable[_S], /) -> Iterator[tuple[_T, _S]]: ...
@overload
# @param iterables: the values; @param repeat: how often.
def product(*iterables: Iterable[Any], repeat: int = 1) -> Iterator[tuple[Any, ...]]: ...

@overload
# @param iter1: values 1; @param iter2: values 2; @param fillvalue: what stands for a missing one.
def zip_longest(iter1: Iterable[_T], iter2: Iterable[_S], /, *, fillvalue: Any = None) -> Iterator[tuple[_T | None, _S | None]]: ...
@overload
# @param iterables: the values; @param fillvalue: what stands for a missing one.
def zip_longest(*iterables: Iterable[Any], fillvalue: Any = None) -> Iterator[tuple[Any, ...]]: ...

# @param iterable: the values; @param n: the number.
def tee(iterable: Iterable[_T], n: int = 2, /) -> tuple[Iterator[_T], ...]: ...
