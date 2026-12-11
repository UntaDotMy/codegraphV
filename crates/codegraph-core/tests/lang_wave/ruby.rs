//! Ruby: upstream 932a7fab (which of several classes of one name a constant means).

/// Upstream 932a7fab (`ruby-namesake-classes.test.ts`): Ruby's constant lookup finds a bare
/// constant from where it is written (the namespaces around it, the ancestors of the innermost
/// one, the top level), and a test suite's classes exist only in that suite's runs. A reference to
/// the constant and a call on it choose the same class. The files are rails' shapes, cut down.
mod ruby_namesake_classes {
    use crate::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    const FILES: &[(&str, &str)] = &[
        (
            "activemodel/lib/active_model/validations.rb",
            "module ActiveModel\n  module Validations\n    extend ActiveSupport::Concern\n\n    included do\n      extend HelperMethods\n    end\n\n    module ClassMethods\n      def validates_with(*args)\n        args\n      end\n    end\n\n    module HelperMethods\n      def validates_length_of(*attr_names)\n        attr_names\n      end\n    end\n\n    def valid?\n      true\n    end\n  end\nend\n",
        ),
        ("activemodel/test/models/topic.rb", "class Topic\n  include ActiveModel::Validations\nend\n"),
        (
            "activemodel/test/cases/length_validation_test.rb",
            "require \"models/topic\"\n\nclass LengthValidationTest\n  def test_length\n    Topic.validates_length_of(:title, is: 5)\n    Topic.validates_with(:title)\n  end\nend\n",
        ),
        (
            "activerecord/lib/active_record/validations.rb",
            "module ActiveRecord\n  module Validations\n    module ClassMethods\n      def validates_length_of(*attr_names)\n        attr_names\n      end\n    end\n\n    def valid?\n      true\n    end\n  end\n\n  class Base\n    extend Validations::ClassMethods\n    include Validations\n  end\nend\n",
        ),
        ("activerecord/test/models/topic.rb", "class Topic < ActiveRecord::Base\nend\n"),
        (
            "activerecord/test/cases/length_validation_test.rb",
            "require \"models/topic\"\n\nclass ActiveRecordLengthTest\n  def test_length\n    Topic.validates_length_of(:title, is: 5)\n  end\nend\n",
        ),
        // A namesake nested in a test, nearer by folder to the other tests than the top-level `Topic`.
        (
            "activerecord/test/cases/serialized_attribute_test.rb",
            "class SerializedAttributeTest\n  class Topic < ActiveRecord::Base\n    def self.serialized\n      true\n    end\n  end\n\n  def test_nested\n    Topic.serialized\n  end\nend\n",
        ),
        // A constant of a module the class includes.
        (
            "activerecord/test/cases/migration/helper.rb",
            "module Migration\n  module TestHelper\n    class TestModel < ActiveRecord::Base\n      def self.reset_column_information\n        nil\n      end\n    end\n  end\nend\n",
        ),
        (
            "activerecord/test/cases/migration/compatibility_test.rb",
            "module Migration\n  class CompatibilityTest\n    class TestModel < ActiveRecord::Base\n      def self.reset_column_information\n        nil\n      end\n    end\n  end\nend\n",
        ),
        (
            "activerecord/test/cases/migration/column_attributes_test.rb",
            "module Migration\n  class ColumnAttributesTest\n    include TestHelper\n\n    def test_reset\n      TestModel.reset_column_information\n    end\n  end\nend\n",
        ),
        // A bare call in an instance method, with two methods of the name up the class's ancestors:
        // `Behavior#render` comes before the `RenderingHelper` that `Behavior` includes.
        (
            "actionview/lib/action_view/helpers.rb",
            "module ActionView\n  module Helpers\n    module RenderingHelper\n      def render(options = {})\n        options\n      end\n    end\n\n    include RenderingHelper\n  end\nend\n",
        ),
        (
            "actionview/lib/action_view/test_case.rb",
            "module ActionView\n  class TestCase\n    module Behavior\n      include ActionView::Helpers\n\n      def render(options = {})\n        options\n      end\n    end\n\n    include Behavior\n  end\nend\n",
        ),
        (
            "actionview/test/template/test_case_test.rb",
            "module ActionView\n  class TestCase\n    module SharedTests\n    end\n  end\n\n  class AssertionsTest < ActionView::TestCase\n    def render_from_helper\n      render(plain: \"foo\")\n    end\n  end\nend\n",
        ),
        // A receiver named after a class, and a namesake in another suite's tests that ActiveRecord answers for.
        (
            "activerecord/lib/active_record/attribute_methods.rb",
            "module ActiveRecord\n  module AttributeMethods\n    def attributes\n      {}\n    end\n  end\n\n  class Base\n    include AttributeMethods\n  end\nend\n",
        ),
        ("activerecord/test/models/attachment.rb", "class Attachment < ActiveRecord::Base\nend\n"),
        ("actiontext/lib/action_text/attachment.rb", "module ActionText\n  class Attachment\n    def to_html\n      \"\"\n    end\n  end\nend\n"),
        (
            "actiontext/lib/action_text/trix_attachment.rb",
            "module ActionText\n  class TrixAttachment\n    class << self\n      def from_attributes(attributes)\n        new(attributes)\n      end\n    end\n\n    def initialize(attributes)\n      @attributes = attributes\n    end\n\n    def attributes\n      @attributes\n    end\n  end\nend\n",
        ),
        (
            "actiontext/test/unit/trix_attachment_test.rb",
            "class ActionText::TrixAttachmentTest\n  def test_previewable\n    assert_attachment_attribute(attachment(previewable: \"\"), \"previewable\", false)\n  end\n\n  def assert_attachment_attribute(attachment, name, value)\n    attachment.attributes[name]\n  end\n\n  def attachment(**attributes)\n    ActionText::TrixAttachment.from_attributes(attributes)\n  end\nend\n",
        ),
        // A module's own method, and a namesake in another suite's test double.
        ("activerecord/lib/active_record.rb", "module ActiveRecord\n  def self.after_all_transactions_commit(&block)\n    yield\n  end\nend\n"),
        (
            "activejob/test/cases/enqueue_after_transaction_commit_test.rb",
            "class EnqueueAfterTransactionCommitTest\n  class FakeActiveRecord\n    def after_all_transactions_commit(&block)\n      yield\n    end\n  end\nend\n",
        ),
        (
            "activerecord/test/cases/transactions_test.rb",
            "class TransactionTest\n  def test_after_all_transactions_commit\n    ActiveRecord.after_all_transactions_commit { nil }\n  end\nend\n",
        ),
        // A class the application defines: the test app's is nearer than a guide's script, and
        // neither runs with the library.
        (
            "actionmailbox/app/models/action_mailbox/inbound_email/routable.rb",
            "module ActionMailbox\n  class InboundEmail\n    module Routable\n      def route\n        ApplicationMailbox.route self\n      end\n    end\n  end\nend\n",
        ),
        ("actionmailbox/test/dummy/app/mailboxes/application_mailbox.rb", "class ApplicationMailbox\n  def self.route(email)\n    email\n  end\nend\n"),
        ("guides/bug_report_templates/action_mailbox.rb", "class ApplicationMailbox\n  def self.route(email)\n    email\n  end\nend\n"),
        // A module a library reopens, and another suite reopens nearer.
        ("activesupport/lib/active_support/i18n_railtie.rb", "module I18n\n  class Railtie\n  end\nend\n"),
        ("actionmailer/spec/i18n_spec.rb", "module I18n\n  def self.spec_helper\n    nil\n  end\nend\n"),
        ("actionmailer/test/base_test.rb", "class MailerBaseTest\n  def with_translation\n    I18n.backend\n  end\nend\n"),
        // A call on `self.class` of a name a library's test helper declares and another suite's test double too.
        (
            "activesupport/lib/active_support/testing/setup_and_teardown.rb",
            "module ActiveSupport\n  module Testing\n    module SetupAndTeardown\n      module AroundCallbackSupport\n        def send(*args)\n          super\n        end\n      end\n    end\n  end\nend\n",
        ),
        ("actionpack/test/support/fake_transport.rb", "class FakeTransport\n  def send(*args)\n    args\n  end\nend\n"),
        ("activemodel/test/cases/teardown_test.rb", "class TeardownTest\n  def teardown\n    self.class.send(:remove_const, :Person)\n  end\nend\n"),
        // A bare call production code makes, of a name a test helper declares nearer to it and one
        // other library declares farther off.
        ("foo/lib/foo/runner.rb", "module Foo\n  module Runner\n    def self.run\n      frobnicate(1)\n    end\n  end\nend\n"),
        ("foo/test/support/frob_helper.rb", "module FrobHelper\n  def frobnicate(x)\n    x\n  end\nend\n"),
        ("bar/lib/bar/frob.rb", "module Bar\n  module Frob\n    def frobnicate(x)\n      x\n    end\n  end\nend\n"),
        // A library's own code in a folder named `test`.
        (
            "railties/lib/rails/commands/test/test_command.rb",
            "module Rails\n  module Command\n    class TestCommand\n      def self.perform(*args)\n        args\n      end\n    end\n  end\nend\n",
        ),
        ("railties/test/commands/test_test.rb", "class TestCommandTest\n  def test_perform\n    Rails::Command::TestCommand.perform(1)\n  end\nend\n"),
        // A suite with no class of the name.
        ("railties/test/engine_test.rb", "class EngineTest\n  def test_topic\n    Topic.validates_length_of(:title)\n  end\nend\n"),
    ];

    /// Per caller (a method's qualified name), its `calls` and `references` edges as
    /// `(kind, refName, target qualified, target file)`, indexed once.
    type Links = HashMap<String, Vec<(EdgeKind, String, String, String)>>;

    fn links() -> &'static Links {
        static LINKS: OnceLock<Links> = OnceLock::new();
        LINKS.get_or_init(|| {
            let p = index(FILES);
            let mut out: Links = HashMap::new();
            for m in p.by_kinds(&[NodeKind::Method, NodeKind::Function]) {
                for e in p.out(&m.id, &[EdgeKind::Calls, EdgeKind::References]) {
                    let t = p.node_of(&e.target);
                    let ref_name = e.metadata.as_ref().and_then(|md| md.get("refName")).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    out.entry(m.qualified_name.clone()).or_default().push((e.kind, ref_name, t.qualified_name, t.file_path.replace('\\', "/")));
                }
            }
            out
        })
    }

    /// Upstream's `targets`: `qualified @file` of the edges of `kind` from `caller` for `reference`
    /// (a `calls` edge's `refName`; a `references` edge's target's last name), once each.
    fn targets(kind: EdgeKind, caller: &str, reference: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (k, ref_name, q, f) in links().get(caller).map(Vec::as_slice).unwrap_or(&[]) {
            let matches = if kind == EdgeKind::References { q.rsplit("::").next() == Some(reference) } else { ref_name == reference };
            let row = format!("{q} @{f}");
            if *k == kind && matches && !out.contains(&row) {
                out.push(row);
            }
        }
        out
    }

    const CALLS: EdgeKind = EdgeKind::Calls;
    const REFS: EdgeKind = EdgeKind::References;

    #[test]
    fn a_call_reaches_what_the_calling_suites_class_answers_through_its_concerns_included_block() {
        assert_eq!(
            targets(CALLS, "LengthValidationTest::test_length", "Topic.validates_length_of"),
            strs(&["ActiveModel::Validations::HelperMethods::validates_length_of @activemodel/lib/active_model/validations.rb"])
        );
        assert_eq!(
            targets(CALLS, "LengthValidationTest::test_length", "Topic.validates_with"),
            strs(&["ActiveModel::Validations::ClassMethods::validates_with @activemodel/lib/active_model/validations.rb"])
        );
    }

    #[test]
    fn a_call_still_reaches_the_other_suites_ancestors_from_that_suite() {
        assert_eq!(
            targets(CALLS, "ActiveRecordLengthTest::test_length", "Topic.validates_length_of"),
            strs(&["ActiveRecord::Validations::ClassMethods::validates_length_of @activerecord/lib/active_record/validations.rb"])
        );
    }

    #[test]
    fn a_call_reaches_nothing_from_a_suite_that_declares_no_such_class() {
        assert_eq!(targets(CALLS, "EngineTest::test_topic", "Topic.validates_length_of"), Vec::<String>::new());
    }

    #[test]
    fn a_call_reaches_a_librarys_code_in_a_lib_test_folder_which_is_no_suite() {
        assert_eq!(
            targets(CALLS, "TestCommandTest::test_perform", "Rails::Command::TestCommand.perform"),
            strs(&["Rails::Command::TestCommand::perform @railties/lib/rails/commands/test/test_command.rb"])
        );
    }

    #[test]
    fn a_bare_constant_is_the_class_nested_around_it_else_the_top_level_one_whatever_is_nearer_by_folder() {
        assert_eq!(
            targets(CALLS, "SerializedAttributeTest::test_nested", "Topic.serialized"),
            strs(&["SerializedAttributeTest::Topic::serialized @activerecord/test/cases/serialized_attribute_test.rb"])
        );
        assert_eq!(targets(REFS, "ActiveRecordLengthTest::test_length", "Topic"), strs(&["Topic @activerecord/test/models/topic.rb"]));
    }

    #[test]
    fn a_bare_constant_is_a_constant_of_a_module_its_class_includes() {
        assert_eq!(
            targets(CALLS, "Migration::ColumnAttributesTest::test_reset", "TestModel.reset_column_information"),
            strs(&["Migration::TestHelper::TestModel::reset_column_information @activerecord/test/cases/migration/helper.rb"])
        );
    }

    #[test]
    fn a_bare_constant_is_referenced_as_the_class_a_call_on_it_reaches() {
        assert_eq!(targets(REFS, "LengthValidationTest::test_length", "Topic"), strs(&["Topic @activemodel/test/models/topic.rb"]));
        assert_eq!(targets(REFS, "EngineTest::test_topic", "Topic"), Vec::<String>::new());
    }

    #[test]
    fn a_bare_constant_is_no_class_of_a_program_the_reference_may_not_be_part_of() {
        assert_eq!(targets(REFS, "ActionMailbox::InboundEmail::Routable::route", "ApplicationMailbox"), Vec::<String>::new());
    }

    #[test]
    fn a_bare_constant_is_the_librarys_module_though_another_suite_reopens_it_nearer() {
        assert_eq!(targets(REFS, "MailerBaseTest::with_translation", "I18n"), strs(&["I18n @activesupport/lib/active_support/i18n_railtie.rb"]));
    }

    #[test]
    fn a_receiver_named_after_a_class_is_no_class_of_another_test_suite() {
        let got = targets(CALLS, "ActionText::TrixAttachmentTest::assert_attachment_attribute", "attachment.attributes");
        assert!(!got.contains(&"ActiveRecord::AttributeMethods::attributes @activerecord/lib/active_record/attribute_methods.rb".to_string()), "{got:?}");
    }

    #[test]
    fn a_receiver_still_reaches_the_one_method_of_the_name_it_names_once_another_suites_is_out() {
        assert_eq!(
            targets(CALLS, "TransactionTest::test_after_all_transactions_commit", "ActiveRecord.after_all_transactions_commit"),
            strs(&["ActiveRecord::after_all_transactions_commit @activerecord/lib/active_record.rb"])
        );
    }

    #[test]
    fn a_receiver_is_no_guess_at_the_one_method_of_the_name_left_once_another_suites_is_out() {
        assert_eq!(targets(CALLS, "TeardownTest::teardown", "self.class.send"), Vec::<String>::new());
    }

    #[test]
    fn a_bare_call_nothing_types_is_no_guess_at_the_one_method_left_when_a_suites_are_out() {
        assert_eq!(targets(CALLS, "Foo::Runner::run", "frobnicate"), Vec::<String>::new());
    }

    #[test]
    fn a_bare_call_in_an_instance_method_runs_the_method_the_first_of_the_classs_ancestors_declares() {
        assert_eq!(
            targets(CALLS, "ActionView::AssertionsTest::render_from_helper", "render"),
            strs(&["ActionView::TestCase::Behavior::render @actionview/lib/action_view/test_case.rb"])
        );
    }
}
