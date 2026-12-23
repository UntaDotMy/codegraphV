from typing import *

_E = TypeVar("_E")

class _AssertRaisesContext(Generic[_E]):
    exception: _E
    expected: Type[_E]
    def __enter__(self) -> Self: ...

class TestCase:
    @overload
    # @param expected_exception: the exception, or several; @param callable: the function; @param args: the arguments; @param kwargs: arguments by name.
    def assertRaises(self, expected_exception: Type[_E] | Tuple[Type[_E], ...], callable: Callable[..., Any], *args: Any, **kwargs: Any) -> None: ...
    @overload
    # @param expected_exception: the exception, or several; @param msg: what is said when it fails.
    def assertRaises(self, expected_exception: Type[_E] | Tuple[Type[_E], ...], *, msg: Any = None) -> _AssertRaisesContext[_E]: ...
    @overload
    # @param expected_exception: the exception, or several; @param expected_regex: what the message has to match; @param callable: the function; @param args: the arguments; @param kwargs: arguments by name.
    def assertRaisesRegex(self, expected_exception: Type[_E] | Tuple[Type[_E], ...], expected_regex: Any, callable: Callable[..., Any], *args: Any, **kwargs: Any) -> None: ...
    @overload
    # @param expected_exception: the exception, or several; @param expected_regex: what the message has to match; @param msg: what is said when it fails.
    def assertRaisesRegex(self, expected_exception: Type[_E] | Tuple[Type[_E], ...], expected_regex: Any, *, msg: Any = None) -> _AssertRaisesContext[_E]: ...
    # @param cm: the context manager.
    def enterContext(self, cm: ContextManager[_E]) -> _E: ...

class IsolatedAsyncioTestCase(TestCase): ...
